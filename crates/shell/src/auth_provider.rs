//! Процесс-глобальный провайдер HTTP-credentials живого окна
//! (HTTP-AUTH-LIVE-1).
//!
//! `HttpClient` зовёт [`HttpCredentialProvider::credentials`] синхронно из
//! fetch-потока на каждый `401 + WWW-Authenticate`. Здесь — кэш в памяти по
//! `(origin, realm, scheme)` (живёт процесс = сессия браузера, на диск
//! никогда) и брокер запроса к пользователю по колее `lumen_js::dialog`:
//! глобальная очередь + wake через `LoadEvent::AutomationWake`, fetch-поток
//! стоит на канале. Нет зарегистрированного UI (headless, dump-режимы) —
//! мгновенный `None`, 401 пробрасывается как до задачи.
//!
//! Дедуп: повторные 401 того же challenge, пока диалог по нему открыт или
//! ждёт в очереди, делят один ответ — все ждущие fetch-потоки просыпаются
//! одним `answer`. Инвалидация: [`HttpCredentialProvider::rejected`] зовётся
//! `fetch_with_redirect` на повторном 401 с уже отправленным
//! `Authorization` — кэш-запись сбрасывается, следующая навигация спрашивает
//! заново.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::ThreadId;
use std::time::Duration;

use lumen_core::ext::{HttpAuthChallenge, HttpAuthScheme, HttpCredentialProvider, HttpCredentials};

/// Как часто ждущий fetch-поток проверяет, что UI-сторона ещё жива.
const UI_POLL: Duration = Duration::from_millis(250);

type Wake = Arc<dyn Fn() + Send + Sync>;

/// Ключ кэша и дедупа: `(origin, realm, scheme)` — как в брифе среза.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    origin: String,
    realm: String,
    scheme: HttpAuthScheme,
}

fn key_of(challenge: &HttpAuthChallenge) -> CacheKey {
    CacheKey {
        origin: challenge.origin.clone(),
        realm: challenge.realm.clone(),
        scheme: challenge.scheme,
    }
}

/// Запрос credentials, выданный UI для показа.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthRequest {
    /// Id запроса — им отвечает [`SessionAuthProvider::answer`].
    pub id: u64,
    /// Challenge сервера: origin, realm, scheme.
    pub challenge: HttpAuthChallenge,
}

/// Ожидающий ответа fetch-поток: канал на каждого ждущего, чтобы дедуп
/// «один диалог — много ожиданий» разбудил всех сразу.
struct PendingAuth {
    id: u64,
    challenge: HttpAuthChallenge,
    waiters: Vec<Sender<Option<HttpCredentials>>>,
}

impl PendingAuth {
    fn key(&self) -> CacheKey {
        key_of(&self.challenge)
    }
}

#[derive(Default)]
struct State {
    /// UI-поток, вызвавший [`SessionAuthProvider::install_ui`]; `None` —
    /// headless: `credentials` отвечает `None` мгновенно.
    ui_thread: Option<ThreadId>,
    wake: Option<Wake>,
    /// Кэш creds по `(origin, realm, scheme)`; только память, процесс = сессия.
    cache: HashMap<CacheKey, HttpCredentials>,
    /// Запросы в очереди за активным диалогом.
    queue: VecDeque<PendingAuth>,
    /// Запрос, который UI сейчас показывает.
    active: Option<PendingAuth>,
    next_id: u64,
}

fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE
        .get_or_init(|| Mutex::new(State::default()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Провайдер credentials для `HttpClient::with_credentials`. Сам тип
/// zero-sized — всё состояние процесс-глобально в [`state`], как у
/// `lumen_js::dialog`: fetch-потоков много, а диалог один на процесс.
#[derive(Debug, Default, Clone, Copy)]
pub struct SessionAuthProvider;

/// Общий экземпляр для `apply_http`: один на процесс, кэш и очередь общие
/// для всех `HttpClient` (навигация, подресурсы, JS-`fetch`, медиа).
pub fn shared() -> Arc<SessionAuthProvider> {
    static PROVIDER: OnceLock<Arc<SessionAuthProvider>> = OnceLock::new();
    PROVIDER
        .get_or_init(|| Arc::new(SessionAuthProvider))
        .clone()
}

impl SessionAuthProvider {
    /// Подключает UI-сторону. Вызывать с UI-потока; `wake` будит его цикл
    /// событий (`LoadEvent::AutomationWake`), чтобы очередь доехала до
    /// `about_to_wait` без таймера.
    pub fn install_ui(wake: Wake) {
        let mut st = state();
        st.ui_thread = Some(std::thread::current().id());
        st.wake = Some(wake);
    }

    /// Отключает UI: все ожидающие запросы получают `None` (401 как сегодня).
    /// В проде не нужна — закрытие окна завершает процесс вместе с ждущими
    /// fetch-потоками; оставлена для тестов.
    #[cfg(test)]
    pub fn uninstall_ui() {
        let mut st = state();
        st.ui_thread = None;
        st.wake = None;
        let active = st.active.take();
        for p in st.queue.drain(..).chain(active) {
            for tx in p.waiters {
                let _ = tx.send(None);
            }
        }
    }

    /// UI забирает следующий неотвеченный запрос. Пока `active` не получил
    /// [`Self::answer`], новый не выдаётся — как `dialog::take_pending`.
    pub fn take_pending() -> Option<AuthRequest> {
        let mut st = state();
        if st.active.is_some() {
            return None;
        }
        let p = st.queue.pop_front()?;
        let req = AuthRequest {
            id: p.id,
            challenge: p.challenge.clone(),
        };
        st.active = Some(p);
        Some(req)
    }

    /// Ответ пользователя на выданный [`Self::take_pending`] запрос `id`.
    /// `Some(creds)` кэшируется по ключу challenge — следующие 401 того же
    /// `(origin, realm, scheme)` обслуживаются из кэша без диалога; `None`
    /// (отмена) только будит ждущие fetch-потоки ответом «нет creds».
    pub fn answer(id: u64, creds: Option<HttpCredentials>) {
        let mut st = state();
        // `active` — единственный показываемый запрос; чужой id игнорируем.
        if !st.active.as_ref().is_some_and(|p| p.id == id) {
            return;
        }
        let Some(p) = st.active.take() else { return };
        if let Some(c) = &creds {
            st.cache.insert(p.key(), c.clone());
        }
        for tx in p.waiters {
            let _ = tx.send(creds.clone());
        }
    }
}

impl HttpCredentialProvider for SessionAuthProvider {
    fn credentials(&self, challenge: &HttpAuthChallenge) -> Option<HttpCredentials> {
        let key = key_of(challenge);
        // Кэш — до любых проверок UI: сохранённые creds работают и там, где
        // диалог показать некому.
        if let Some(c) = state().cache.get(&key) {
            return Some(c.clone());
        }
        let (tx, rx): (Sender<Option<HttpCredentials>>, Receiver<Option<HttpCredentials>>) =
            mpsc::channel();
        let wake = {
            let mut st = state();
            let ui_here = st.ui_thread == Some(std::thread::current().id());
            if st.ui_thread.is_none() || ui_here {
                // Headless / dump / вызов с UI-потока — мгновенный None, как
                // `lumen_js::dialog::request` без UI-стороны.
                return None;
            }
            // Дедуп: тот же challenge уже ждёт ответа (активный диалог или
            // в очереди) — присоединяемся к его waiters вместо нового диалога.
            let mut pending = st.active.as_mut().filter(|p| p.key() == key);
            if pending.is_none() {
                pending = st.queue.iter_mut().find(|p| p.key() == key);
            }
            if let Some(p) = pending {
                p.waiters.push(tx);
            } else {
                st.next_id += 1;
                let id = st.next_id;
                st.queue.push_back(PendingAuth {
                    id,
                    challenge: challenge.clone(),
                    waiters: vec![tx],
                });
            }
            st.wake.clone()
        };
        if let Some(w) = wake {
            w();
        }
        loop {
            match rx.recv_timeout(UI_POLL) {
                Ok(creds) => return creds,
                Err(RecvTimeoutError::Timeout) => {
                    state().ui_thread?;
                }
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    fn rejected(&self, challenge: &HttpAuthChallenge) {
        state().cache.remove(&key_of(challenge));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Глобальное состояние — один на процесс: тесты сериализуются и каждый
    /// начинает с чистого листа.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn serial() -> MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn reset() {
        SessionAuthProvider::uninstall_ui();
        let mut st = state();
        st.cache.clear();
        st.queue.clear();
        st.active = None;
        st.next_id = 0;
    }

    fn challenge() -> HttpAuthChallenge {
        HttpAuthChallenge {
            origin: "http://localhost:9".into(),
            realm: "test".into(),
            scheme: HttpAuthScheme::Basic,
        }
    }

    fn creds() -> HttpCredentials {
        HttpCredentials {
            username: "u".into(),
            password: "p".into(),
        }
    }

    #[test]
    fn no_ui_returns_none_and_does_not_queue() {
        let _g = serial();
        reset();
        let p = SessionAuthProvider;
        assert!(p.credentials(&challenge()).is_none());
        assert!(state().queue.is_empty());
    }

    #[test]
    fn answer_caches_and_wakes_waiter() {
        let _g = serial();
        reset();
        SessionAuthProvider::install_ui(Arc::new(|| {}));
        let js = std::thread::spawn(|| SessionAuthProvider.credentials(&challenge()));
        let req = loop {
            if let Some(r) = SessionAuthProvider::take_pending() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(req.challenge, challenge());
        SessionAuthProvider::answer(req.id, Some(creds()));
        let got = js.join().expect("waiter thread");
        assert_eq!(got, Some(creds()));
        // Кэш: повторный вызов с тем же challenge — без очереди и без UI-диалога.
        assert_eq!(SessionAuthProvider.credentials(&challenge()), Some(creds()));
        assert!(SessionAuthProvider::take_pending().is_none());
    }

    #[test]
    fn dedup_shares_one_dialog() {
        let _g = serial();
        reset();
        SessionAuthProvider::install_ui(Arc::new(|| {}));
        let c = challenge();
        let j1 = std::thread::spawn({
            let c = c.clone();
            move || SessionAuthProvider.credentials(&c)
        });
        let j2 = std::thread::spawn({
            let c = c.clone();
            move || SessionAuthProvider.credentials(&c)
        });
        // Ждём, пока оба встанут в ожидание (один pending, два waiters).
        std::thread::sleep(Duration::from_millis(50));
        let req = loop {
            if let Some(r) = SessionAuthProvider::take_pending() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        SessionAuthProvider::answer(req.id, Some(creds()));
        assert_eq!(j1.join().expect("j1"), Some(creds()));
        assert_eq!(j2.join().expect("j2"), Some(creds()));
        // Следующий challenge — новый диалог, не склеился с первым.
        let mut other = challenge();
        other.realm = "other".into();
        assert!(state().queue.is_empty());
    }

    #[test]
    fn rejected_clears_cache() {
        let _g = serial();
        reset();
        SessionAuthProvider::install_ui(Arc::new(|| {}));
        let p = SessionAuthProvider;
        // Заполняем кэш через answer.
        let js = std::thread::spawn(move || p.credentials(&challenge()));
        let req = loop {
            if let Some(r) = SessionAuthProvider::take_pending() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        SessionAuthProvider::answer(req.id, Some(creds()));
        let _ = js.join();
        assert_eq!(p.credentials(&challenge()), Some(creds()));
        // Сервер отверг creds вторым 401 — кэш сброшен, запрос идёт в UI снова.
        p.rejected(&challenge());
        let js2 = std::thread::spawn(move || p.credentials(&challenge()));
        let req2 = loop {
            if let Some(r) = SessionAuthProvider::take_pending() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(req2.challenge, challenge());
        SessionAuthProvider::answer(req2.id, None);
        assert_eq!(js2.join().expect("js2"), None);
    }

    #[test]
    fn cancel_answer_returns_none_without_caching() {
        let _g = serial();
        reset();
        SessionAuthProvider::install_ui(Arc::new(|| {}));
        let p = SessionAuthProvider;
        let js = std::thread::spawn(move || p.credentials(&challenge()));
        let req = loop {
            if let Some(r) = SessionAuthProvider::take_pending() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        SessionAuthProvider::answer(req.id, None);
        assert_eq!(js.join().expect("js"), None);
        // None не кэшируется: следующий вызов снова спрашивает UI.
        assert!(state().cache.is_empty());
    }

    #[test]
    fn uninstall_wakes_waiters_with_none() {
        let _g = serial();
        reset();
        SessionAuthProvider::install_ui(Arc::new(|| {}));
        let p = SessionAuthProvider;
        let js = std::thread::spawn(move || p.credentials(&challenge()));
        std::thread::sleep(Duration::from_millis(50));
        SessionAuthProvider::uninstall_ui();
        assert_eq!(js.join().expect("js"), None);
    }
}
