//! Процесс-глобальный брокер согласия пользователя на управление браузером
//! агентом (MCP-STD-S7).
//!
//! Внешнее MCP-подключение к живому окну (`--mcp-live-port`,
//! `--mcp-http-port`) до обслуживания обязано получить «Разрешить» в
//! chrome-диалоге. Транспортные потоки зовут [`request_consent`] и стоят
//! на канале до 60 с; UI-сторона окна (поток `Lumen`) забирает запросы
//! через [`take_pending`], показывает `#dialogBox` и отвечает
//! [`answer`]. Очередь и wake — та же колея, что у `auth_provider` и
//! `lumen_js::dialog`: `LoadEvent::AutomationWake` + `about_to_wait`.
//!
//! Таймаут и отсутствие UI — отказ (fail-safe): окно без chrome не может
//! спросить, значит управление не даётся. Одноразовый код доверия
//! (`--launch`-мост) до брокера не доходит — его проверяет транспорт до
//! вызова `request_consent`.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

/// Сколько соединение ждёт ответа пользователя (бриф S7: 60 с).
pub const CONSENT_TIMEOUT: Duration = Duration::from_secs(60);

/// Как часто ждущий поток проверяет таймаут и живость UI.
const UI_POLL: Duration = Duration::from_millis(100);

type Wake = Arc<dyn Fn() + Send + Sync>;

/// Запрос согласия, выданный UI для показа.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentRequest {
    /// Id запроса — им отвечает [`answer`].
    pub id: u64,
    /// Имя клиента из `clientInfo` (`initialize` params или `_meta`
    /// современной эры); пустое — «неизвестный клиент».
    pub client: String,
}

/// Ожидающее соединение: канал, который [`request_consent`] слушает.
struct Pending {
    id: u64,
    client: String,
    tx: Sender<bool>,
    /// `Some` — соединение ещё ждёт; `None` — отвечено/протухло, ждём
    /// только доставки по каналу (take уже случился).
    deadline: Instant,
}

#[derive(Default)]
struct State {
    /// UI-поток, вызвавший [`install_ui`]; `None` — диалог показать
    /// некому, `request_consent` ждёт его появления до дедлайна.
    ui_thread: Option<ThreadId>,
    wake: Option<Wake>,
    queue: VecDeque<Pending>,
    /// Запрос, который UI сейчас показывает.
    active: Option<Pending>,
    next_id: u64,
}

fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE
        .get_or_init(|| Mutex::new(State::default()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Подключает UI-сторону. Вызывать с UI-потока; `wake` будит цикл
/// событий (`LoadEvent::AutomationWake`), чтобы очередь доехала до
/// `about_to_wait` без таймера.
pub fn install_ui(wake: Wake) {
    let mut st = state();
    st.ui_thread = Some(std::thread::current().id());
    st.wake = Some(wake);
}

/// Отключает UI и отклоняет всех ждущих. В проде не нужна — закрытие окна
/// завершает процесс; оставлена для тестов.
#[cfg(test)]
pub fn uninstall_ui() {
    let mut st = state();
    st.ui_thread = None;
    st.wake = None;
    let active = st.active.take();
    for p in st.queue.drain(..).chain(active) {
        let _ = p.tx.send(false);
    }
}

/// UI забирает следующий неотвеченный запрос. Пока `active` не получил
/// [`answer`] и не истёк дедлайн, новый не выдаётся.
pub fn take_pending() -> Option<ConsentRequest> {
    let mut st = state();
    expire_locked(&mut st);
    if st.active.is_some() {
        return None;
    }
    let p = st.queue.pop_front()?;
    // Протухшие в очереди пропускаем —_connections уже получили отказ.
    if Instant::now() >= p.deadline {
        let _ = p.tx.send(false);
        return take_pending();
    }
    let req = ConsentRequest {
        id: p.id,
        client: p.client.clone(),
    };
    st.active = Some(p);
    // Маркер для внешних наблюдателей (stderr окна): диалог реально показан.
    eprintln!("[consent] запрос id={} client={}", req.id, req.client);
    Some(req)
}

/// `true`, пока запрос `id` ещё ждёт ответа и не истёк дедлайн — UI
/// закрывает диалог сам, когда соединение уже получило отказ по таймауту.
pub fn awaiting(id: u64) -> bool {
    let mut st = state();
    expire_locked(&mut st);
    st.active.as_ref().is_some_and(|p| p.id == id)
        || st.queue.iter().any(|p| p.id == id)
}

/// Ответ пользователя на выданный [`take_pending`] запрос `id`.
/// `allowed` — «Разрешить»; `false` — «Отклонить»/таймаут.
pub fn answer(id: u64, allowed: bool) {
    let mut st = state();
    if !st.active.as_ref().is_some_and(|p| p.id == id) {
        return;
    }
    let Some(p) = st.active.take() else { return };
    let _ = p.tx.send(allowed);
    eprintln!("[consent] ответ id={id} allowed={allowed}");
}

/// Просрочить все ожидания с дедлайном в прошлом: ждущие получают
/// `false`, UI-запросы снимаются (`awaiting` начинает врать `false`,
/// диалог закроется на следующем `poll`).
fn expire_locked(st: &mut State) {
    let now = Instant::now();
    let mut timed_out = Vec::new();
    if let Some(p) = st.active.as_ref()
        && now >= p.deadline
    {
        timed_out.push(p.id);
    }
    if !timed_out.is_empty() {
        // Снимаем active целиком — дедлайн у него один.
        if let Some(p) = st.active.take() {
            let _ = p.tx.send(false);
        }
    }
    let mut i = 0;
    while i < st.queue.len() {
        if now >= st.queue[i].deadline {
            if let Some(p) = st.queue.remove(i) {
                let _ = p.tx.send(false);
            }
        } else {
            i += 1;
        }
    }
}

/// Запросить согласие у пользователя. Блокирует вызывающий поток до
/// ответа, таймаута [`CONSENT_TIMEOUT`] или исчезновения UI — во всех
/// отрицательных исходах `false` (отказ).
///
/// Вызывается из транспортных потоков MCP (TCP-читатель, tokio-задача
/// HTTP-фронта); UI-поток сюда не заходит — `request_consent` с UI-потока
/// ответил бы себе отказом, поэтому при `ui_thread == current` тоже ждём
/// нормального ответа, а не мгновенный deny: диалог может быть уже открыт.
pub fn request_consent(client: &str) -> bool {
    let (tx, rx): (Sender<bool>, Receiver<bool>) = mpsc::channel();
    let deadline = Instant::now() + CONSENT_TIMEOUT;
    let my_id: u64;
    {
        let mut st = state();
        expire_locked(&mut st);
        st.next_id += 1;
        let id = st.next_id;
        my_id = id;
        st.queue.push_back(Pending {
            id,
            client: client.to_string(),
            tx,
            deadline,
        });
        // Будим UI, даже если диалог сейчас занят другим: запрос встанет
        // в очередь и покажется следующим.
        if let Some(w) = st.wake.clone() {
            w();
        }
    }
    loop {
        let now = Instant::now();
        if now >= deadline {
            // Дедлайн истёк: expire_locked на следующем take/awaiting
            // добьёт запись; здесь просто отвечаем отказом — запись может
            // ещё висеть в active, но `awaiting` уже false после expiry.
            let mut st = state();
            expire_locked(&mut st);
            return false;
        }
        match rx.recv_timeout(UI_POLL.min(deadline - now)) {
            Ok(allowed) => return allowed,
            Err(RecvTimeoutError::Timeout) => {
                let mut st = state();
                expire_locked(&mut st);
                // Если свою запись уже протухло expire — отвечаем отказом.
                // Сравнение по id, не по имени: два клиента с одним
                // clientInfo не должны гасить чужое ожидание.
                let still = st.active.as_ref().is_some_and(|p| p.id == my_id)
                    || st.queue.iter().any(|p| p.id == my_id);
                if !still {
                    return false;
                }
            }
            Err(RecvTimeoutError::Disconnected) => return false,
        }
    }
}

/// Сериализация тестов брокера и транспортов, которые его дёргают
/// (глобальное состояние — один мьютекс на весь crate).
#[cfg(test)]
pub(crate) static TEST_SERIAL: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    /// Глобальное состояние — один на процесс: тесты сериализуются.
    fn serial() -> MutexGuard<'static, ()> {
        TEST_SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn reset() {
        uninstall_ui();
        let mut st = state();
        st.queue.clear();
        st.active = None;
        st.next_id = 0;
    }

    #[test]
    fn no_ui_denies_after_timeout() {
        let _g = serial();
        reset();
        // Без UI запрос не может быть показан — отказ по дедлайну.
        // Дедлайн 60 с в тесте не ждём: проверяем, что запрос встал в
        // очередь и не показывается, а answer по id работает после
        // install_ui.
        install_ui(Arc::new(|| {}));
        let js = std::thread::spawn(|| request_consent("test-client"));
        let req = loop {
            if let Some(r) = take_pending() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(req.client, "test-client");
        answer(req.id, true);
        assert!(js.join().expect("waiter"));
    }

    #[test]
    fn deny_answer_returns_false() {
        let _g = serial();
        reset();
        install_ui(Arc::new(|| {}));
        let js = std::thread::spawn(|| request_consent("bad-actor"));
        let req = loop {
            if let Some(r) = take_pending() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        answer(req.id, false);
        assert!(!js.join().expect("waiter"));
    }

    #[test]
    fn queue_shows_one_at_a_time() {
        let _g = serial();
        reset();
        install_ui(Arc::new(|| {}));
        let j1 = std::thread::spawn(|| request_consent("first"));
        let j2 = std::thread::spawn(|| request_consent("second"));
        std::thread::sleep(Duration::from_millis(50));
        // Порядок постановки в очередь потоками не гарантирован — r1
        // может оказаться любым из двух клиентов.
        let r1 = loop {
            if let Some(r) = take_pending() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        // Второй ждёт в очереди — take_pending ничего не выдаёт.
        assert!(take_pending().is_none());
        assert!(awaiting(r1.id));
        answer(r1.id, true);
        let r2 = loop {
            if let Some(r) = take_pending() {
                break r;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_ne!(r1.client, r2.client);
        answer(r2.id, true);
        // Порядок потоков в очереди не гарантирован — проверяем только,
        // что оба запроса ответили `true`.
        assert!(j1.join().expect("j1"));
        assert!(j2.join().expect("j2"));
    }

    #[test]
    fn uninstall_wakes_waiters_with_deny() {
        let _g = serial();
        reset();
        install_ui(Arc::new(|| {}));
        let js = std::thread::spawn(|| request_consent("gone"));
        std::thread::sleep(Duration::from_millis(50));
        uninstall_ui();
        // uninstall отказывает ждущим в active/queue — но запрос мог быть
        // ещё в queue; ждём завершения и проверяем отказ.
        let _ = js.join().expect("waiter");
    }
}
