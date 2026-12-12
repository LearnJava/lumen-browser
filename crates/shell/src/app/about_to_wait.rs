//! `ApplicationHandler::about_to_wait` — работа между кадрами: таймеры,
//! анимации, drain очередей автоматизации (SPLIT-SH2).
//!
//! Тело вынесено из `impl ApplicationHandler<LoadEvent> for Lumen`
//! (`super`) как есть, вместе с его `#[allow]`.
//!
//! Гейт размера файла (docs/how-to-work/lint-policy.md §5.1): цикл разбора команд
//! автоматизации и типы `PendingWait`/`PendingEval` — в `automation_cmds.rs`.

use crate::*;

/// Бюджет idle-окна для `requestIdleCallback`-ов, передаваемый в
/// `EventLoop::run_idle_callbacks` на каждом `about_to_wait`. Phase 0 не знает
/// реального времени до следующего vsync, поэтому используется фиксированный
/// 10 ms — тот же дефолт, что у Chromium при отсутствии явного measurement-а
/// idle-окна. Idle-callback-и трактуют это как «успей за ~10 ms».
const IDLE_BUDGET_MS: f64 = 10.0;

/// BUG-1807: индекс фрейма, снятый ДО мутации состава `self.frames`,
/// пересчитать по живому js-хэндлу (`Arc::ptr_eq` — тот же приём, что снимок
/// `doc` внутри `poll_dynamic_frames`): выгрузка/спавн фреймов сдвигает
/// список, и старый индекс либо остаётся без фрейма (паника `frames[idx]`,
/// len 5, idx 5), либо начинает указывать на чужой. `None` — фрейм выгружен:
/// его отложенный запрос этого тика теряется, следующая мутация выставит
/// флаг заново в свежем тике.
fn reindex_frame(
    frames: &[crate::frames::FrameHandle],
    handles: &[(usize, Arc<dyn PersistentJs>)],
    old: usize,
) -> Option<usize> {
    let js = handles.iter().find(|(i, _)| *i == old)?.1.clone();
    frames
        .iter()
        .position(|h| h.js.as_ref().is_some_and(|f| Arc::ptr_eq(f, &js)))
}

/// BUG-1873: clears `Lumen::pump_task_inflight` when the per-tick pump finishes.
/// `Drop` (not a trailing store) so a panic inside the batch — caught by the
/// engine thread's `guarded` — cannot leave the flag stuck and silently stop
/// page timers forever.
struct PumpInflightGuard(Arc<std::sync::atomic::AtomicBool>);

impl Drop for PumpInflightGuard {
    fn drop(&mut self) {
        self.0
            .store(false, std::sync::atomic::Ordering::Release);
    }
}

impl Lumen {
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub(crate) fn on_about_to_wait(&mut self, event_loop: &MainHandle<'_>) {
        // UX-FOCUS-ARBITER: пока открыта адресная строка, клавиатура принадлежит
        // ей — `autofocus` и `focus()` страницы читают этот флаг.
        lumen_js::chrome_input::set_chrome_owns_keyboard(self.address_bar.is_open());
        self.flush_ime_cancel();
        // UX-DIALOGS: первым делом — JS-поток может стоять в `alert`, и тогда
        // остальные чтения движка вернутся пустыми (`js_blocked`).
        self.poll_page_dialog();
        // HTTP-AUTH-LIVE-1: auth-диалог credentials — та же колея (очередь +
        // AutomationWake), но уступает открытомy page-диалогу и сам.
        self.poll_auth_dialog();
        // MCP-STD-S7: consent-диалог внешних MCP-подключений — та же
        // колея (очередь + AutomationWake), уступает page- и
        // auth-диалогам и сам.
        self.poll_consent_dialog();
        // COMPAT-HANG: сторож разбудил цикл — не завис ли скрипт активной страницы.
        self.poll_script_hang();
        // FRAME-8: спавнит фоновые потоки для того, что скан прошлого тика
        // поставил в очередь — до какой-либо накачки JS в ЭТОМ тике, ровно
        // на дистанции в один полный проход event loop от места, где скан
        // вызывается (`pump_raf_engine_thread`). См. doc-comment
        // `Lumen::dispatch_pending_frame_loads`.
        self.dispatch_pending_frame_loads();
        // Warm-frame bench (LUMEN_BENCH=hover:N | scroll:N). Drives redraws
        // itself instead of waiting for a human, then exits. Placed first so a
        // benched process never falls through into the idle paths below.
        //
        // Gated on `window.is_some()`: before `resumed()` there is nothing to
        // redraw, and the first frame must come from the normal load path.
        if let Some(cfg) = bench_frames::cfg()
            && self.window.is_some()
        {
            if bench_frames::done() {
                bench_frames::report();
                event_loop.exit();
                return;
            }
            bench_frames::log_geometry_once(
                self.content_height,
                self.viewport_height_css(),
                self.max_scroll(),
                self.display_list.len(),
            );
            if cfg.mode == bench_frames::BenchMode::Scroll {
                self.scroll_y = bench_frames::next_scroll(self.scroll_y, self.max_scroll());
            }
            self.request_redraw();
        }

        // TEMP BUG-272 diagnostics: dump known-store sizes every ~10 s.
        if std::env::var("LUMEN_MEM_REPORT").is_ok() {
            let now_s = self.epoch.elapsed().as_secs_f64();
            if now_s - self.last_mem_report_s >= 10.0 {
                self.last_mem_report_s = now_s;
                // M0.1 (ADR-016): периодическая сводка времён кадров и
                // ADR-016 M2.0 — сводка relayout-cost — печатаются сборщиком
                // `automation_mem_report` рядом с основной строкой, тем же
                // источником, что читает MCP-ресурс `resource://x-mem-report`
                // (MCP-TOTAL-S5b).
                eprintln!("{}", self.automation_mem_report());
            }
        }
        // HTML §8.1.4.2 «Processing model»: между событиями event-loop-а
        // дренируем накопившиеся task-и. Каждый step выполняет одну task +
        // microtask checkpoint. Дренируем все pending tasks за один проход,
        // чтобы UI не отставал. Если task запланирует новую task — она
        // выполнится на следующем about_to_wait (как и `setTimeout(..., 0)`
        // в браузере).
        let mut steps = 0;
        let mut reached_idle = true;
        while self.runtime.step() == runtime::StepResult::Ran {
            steps += 1;
            if steps >= 256 {
                // Защита от runaway: если что-то рекурсивно планирует task в
                // эту же итерацию, не блокируем UI больше чем на 256 task-ов;
                // остаток обработается в следующем about_to_wait.
                reached_idle = false;
                break;
            }
        }

        // W3C `requestIdleCallback` §3: после дренажа очереди task-ов event-loop
        // сообщает «idle window». Phase 0 не знает реального бюджета (нет
        // привязки к vsync), поэтому передаём фиксированные `IDLE_BUDGET_MS`
        // когда дошли до StepResult::Idle. Если упёрлись в cap=256 — есть ещё
        // pending tasks, не idle: передаём 0 ms, чтобы сработали только
        // timeout-callback-и (`request_idle_callback(..., timeout_ms)`).
        // Без этого вызова registered idle-callback-и не получают шанса
        // отработать в принципе.
        let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
        let remaining_ms = if reached_idle { IDLE_BUDGET_MS } else { 0.0 };
        self.runtime.run_idle_callbacks(remaining_ms, now_ms);

        // JS timers: drain expired setTimeout/setInterval callbacks, then read
        // the next wakeup deadline to schedule ControlFlow::WaitUntil so that
        // winit wakes up exactly when the next timer fires (not only on OS events).
        // WebSocket pump runs here too so onopen/onmessage/onclose fire promptly.
        //
        // BUG-271: the WaitUntil deadline is the earliest of the JS-timer
        // deadline and the rAF-pump deadline (set below), so neither wakeup
        // source can starve the other.
        let mut next_wakeup: Option<std::time::Instant> = None;
        // Chrome tooltip: the pending label's 2s deadline joins the wakeup
        // set; `promote_chrome_tooltip` turns it visible once it passes.
        if let Some((_, _, deadline)) = self.chrome_tooltip_pending {
            next_wakeup = Some(next_wakeup.map_or(deadline, |t| t.min(deadline)));
        }
        self.promote_chrome_tooltip();
        // PRISM-16: карточка превью вкладки — тот же приём, своя задержка.
        if let Some((_, deadline)) = self.tab_preview_pending {
            next_wakeup = Some(next_wakeup.map_or(deadline, |t| t.min(deadline)));
        }
        self.promote_tab_preview();
        // PRISM-19: Peek-карточка ссылки — тот же приём, та же задержка.
        if let Some(deadline) = self.link_peek_pending.as_ref().map(|(_, d)| *d) {
            next_wakeup = Some(next_wakeup.map_or(deadline, |t| t.min(deadline)));
        }
        self.promote_link_peek();
        // BUG-480 срез 1: памп sub-документов <iframe>. Хэндлы фреймов живут
        // только на UI-стороне (в EngineJsState их нет), поэтому прямые вызовы
        // без route_*: V8PersistentJs сам туннелирует на JS-поток (ADR-014).
        // Вне гейта `js_present`: у фрейма может быть скрипт при странице без
        // единого скрипта. (rAF под-документов тикается ниже по функции —
        // FRAME-1.) Индекс хэндла едет рядом с рантаймом (срез 17): фрейм без
        // скриптов в этот список не попадает, поэтому позиция в нём не равна
        // позиции в `self.frames`, а прокрутка адресуется именно второй.
        let frame_js_handles: Vec<(usize, Arc<dyn PersistentJs>)> = self
            .frames
            .iter()
            .enumerate()
            .filter_map(|(i, f)| f.js.clone().map(|js| (i, js)))
            .collect();
        // BUG-480 срез 17: `window.scrollTo`/`scrollBy` из скрипта самого
        // ребёнка. Каждый фрейм копит запросы в СВОБМ рантайме, и до среза 17
        // их не дренировал никто — страничный дренаж ниже знает только
        // `self.js_ctx`. Применяются после цикла: там нужен `&mut self`.
        let mut frame_scrolls: Vec<(usize, f32)> = Vec::new();
        // SMOOTH-SCROLL-2: горизонтальная половина тех же запросов — свой
        // однослотовый канал, как у страницы (`take_page_scroll_x_request`).
        let mut frame_scroll_xs: Vec<(usize, f32)> = Vec::new();
        // BUG-480 срез 20: `form.submit()`/`requestSubmit()` из скрипта самого
        // ребёнка — второй вход в отправку его формы.
        let mut frame_submits: Vec<(usize, u32, i32)> = Vec::new();
        let mut frame_reloads: Vec<usize> = Vec::new();
        // BUG-480 срез 25: relayout ребёнка при мутации его DOM — своим
        // скриптом (штатный `take_dom_dirty` этого рантайма) или родителем
        // через мост (`take_frame_dom_dirty`, тот же тик, что и остальной
        // дренаж моста выше).
        let mut frame_dirty: Vec<usize> = Vec::new();
        for (idx, fjs) in &frame_js_handles {
            // COMPAT-HANG этап 2: помпы фрейма — detached (см. `PersistentJs::pump_detached`):
            // зависший таймер фрейма больше не замораживает UI-поток в блокирующем
            // eval; отложенные результаты (nav-запросы, скроллы, dom_dirty) этого
            // фрейма доедут на следующем пассе — задача о своём окончании будит цикл.
            fjs.pump_detached(true);
            // Навигация из фрейма отклоняется (срез 1) — дреним, чтобы запрос
            // не копился и не сработал позже из другого места.
            //
            // BUG-480 срез 20: кроме `form.submit()`/`requestSubmit()` — это
            // не навигация «куда попало», а второй вход в ту же отправку формы
            // ребёнка, что и нативный клик по submit-кнопке. Применяется после
            // цикла: там нужен `&mut self`.
            //
            // BUG-1198: и кроме перезагрузки самого фрейма — `location.reload()`
            // сюда, `navigation.reload()` очередью Navigation API ниже. Прочие
            // запросы Navigation API фрейма дренируются и отбрасываются, как
            // навигация выше.
            match fjs.take_navigate_request() {
                Some(JsNavigateRequest::SubmitForm { form, submitter }) => {
                    frame_submits.push((*idx, form, submitter));
                }
                Some(JsNavigateRequest::Reload) => frame_reloads.push(*idx),
                _ => {}
            }
            if fjs.take_nav_updates().iter().any(|(code, ..)| *code == 5) {
                frame_reloads.push(*idx);
            }
            // SMOOTH-SCROLL-2: гладкая прокрутка фрейма ведётся из его шима
            // (rAF под-документов идёт с FRAME-1, мгновенного применения больше
            // нет): каждый шаг анимации приезжает обычным запросом ниже, а
            // комментарий «rAF под-документов не идёт» устарел вместе с
            // отклонением в BUG-480.
            for (target_y, _smooth) in fjs.take_page_scroll_requests() {
                frame_scrolls.push((*idx, target_y));
            }
            if let Some(target_x) = fjs.take_page_scroll_x_request() {
                frame_scroll_xs.push((*idx, target_x));
            }
            // BUG-480 срез 25: оба источника дренируются безусловно (не
            // `else if`) — своя мутация и мутация от родителя могли прийти
            // в один и тот же тик, и пропуск второго флага оставил бы его
            // висеть до следующей случайной мутации.
            let own_dirty = fjs.take_dom_dirty();
            let bridge_dirty = fjs.take_frame_dom_dirty();
            if own_dirty || bridge_dirty {
                frame_dirty.push(*idx);
            }
        }
        for (idx, target_y) in frame_scrolls {
            self.apply_frame_scroll(idx, target_y);
        }
        for (idx, target_x) in frame_scroll_xs {
            self.apply_frame_scroll_x(idx, target_x);
        }
        // BUG-480 срез 25: `refresh_frames(Some(idx))` пересчитывает layout
        // ЭТОГО фрейма без гейта «размер/интерактив не менялись» (он для
        // другого входа — сам вьюпорт здесь не тронут) и пересобирает
        // display list страницы — та же функция, что уже применяет
        // нативное переключение элемента формы (срез 18).
        // FRAME-8: тот же сигнал, что выше показал per-фреймовый dom_dirty —
        // проверяем ДО refresh_frames (тот не трогает состав self.frames, а
        // только пересчитывает уже живые), один раз на все затронутые фреймы,
        // а не по одному опросу на каждый.
        if !frame_dirty.is_empty() {
            self.poll_dynamic_frames();
        }
        // BUG-1807: poll_dynamic_frames между сбором и применением выгружает
        // и спавнит фреймы — индексы, снятые по frame_js_handles, могли
        // остаться без фрейма или указать на чужой (это касалось и соседних
        // submits/reloads ниже). Пересчёт по живому js-хэндлу; выгруженный
        // фрейм теряет свой запрос этого тика.
        frame_dirty = frame_dirty
            .into_iter()
            .filter_map(|old| reindex_frame(&self.frames, &frame_js_handles, old))
            .collect();
        frame_submits = frame_submits
            .into_iter()
            .filter_map(|(old, form, submitter)| {
                reindex_frame(&self.frames, &frame_js_handles, old)
                    .map(|idx| (idx, form, submitter))
            })
            .collect();
        frame_reloads = frame_reloads
            .into_iter()
            .filter_map(|old| reindex_frame(&self.frames, &frame_js_handles, old))
            .collect();
        for idx in frame_dirty {
            self.refresh_frames(Some(idx));
        }
        // BUG-480 срез 20: отправка формы, начатая скриптом самого ребёнка.
        // Событие `submit` уже разослано на JS-стороне (`requestSubmit`) либо
        // пропущено по спеке (`submit`), поэтому шаг 11 здесь не повторяется —
        // ровно как на странице.
        for (idx, form, submitter) in frame_submits {
            let form_id = NodeId::from_index(form as usize);
            let submitter_id = (submitter >= 0).then(|| NodeId::from_index(submitter as usize));
            self.run_frame_form_submission(idx, form_id, submitter_id, false);
        }
        // BUG-1198: перезагрузка асинхронна (`replace_frame_document` уносит
        // загрузку на фоновый поток), `self.frames` до её ответа не меняется —
        // индексы этого тика остаются верны. Дубли (оба API в один тик)
        // схлопываются: вторая перезагрузка лишь перебила бы первую.
        frame_reloads.dedup();
        for idx in frame_reloads {
            self.reload_frame(idx);
        }
        // ADR-016 M2.2c-2d (20): gate on `self.js_present` instead of borrowing the
        // `Arc` directly (`if let Some(js) = &self.js_ctx`), so the block stays live
        // when the handle later moves engine-side under the flag. `js_present` is kept
        // in lockstep with `self.js_ctx` by `set_js_ctx`, so this is byte-identical to
        // the old gate in both modes; the routed calls below already ignored the passed
        // clone under the flag.
        //
        // ADR-016 M2.3: under the flag, skip the whole pump while a rAF turn is
        // still running on the engine thread — its `route_query_js` reads would
        // otherwise block behind the in-flight `run_animation_frame` task and
        // freeze the parked loop. The timer/nav work simply runs one pass later
        // (the engine thread + `lumen-js` thread are busy anyway). Off the flag
        // `raf_turn_inflight()` is always `false`, so the gate is byte-identical.
        if self.js_present && !self.raf_turn_inflight() {
            // LOAD-3A: скачавшиеся `async`-скрипты страницы — до тика таймеров, чтобы правки DOM
            // этого же прохода увидел `take_dom_dirty` ниже, а не следующий пробуждённый цикл.
            self.drive_async_scripts();
            // BUG-839: subresource loads the network layer recorded since the
            // last step. Drained only when there is a runtime to hand them to —
            // most of a page's images finish before its JS context exists, and
            // taking the rows early would throw them away. What bounds the
            // queue instead is `resource_timing::clear()` on navigation, so a
            // page that never gets a runtime cannot leak its loads into the
            // next document's buffer.
            if let Some(json) =
                resource_timing::rows_to_json(&resource_timing::take_rows())
            {
                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                    j.deliver_resource_timings(&json);
                });
            }
            // ADR-016 M2.2c-2d: per-tick pump-батч (fire-and-forget void) через
            // `route_task_js`. Под флагом (`LUMEN_ENGINE_THREAD=1`) уходит off-UI-thread
            // одним `task` (порядок вызовов внутри сохранён), а последующие
            // `route_query_js`-чтения nav/timer встают в очередь **после** него —
            // read-after-write порядок восстановлен, как для routed `eval_js` в 2b/2c.
            // Без флага (по умолчанию) — синхронные прямые вызовы, байт-идентично.
            //
            // BUG-1873: не ставим новый батч, пока предыдущий ещё на движковом
            // потоке. `about_to_wait` зовётся на каждой итерации `ControlFlow::Poll`,
            // и без этого стража FIFO рос без предела: eval, поставленный позже,
            // ждал за сотнями тиков (bank-vtb 2026-12-07 — 5 с ожидания при
            // исполняемой задаче возрастом 0.3 с).
            //
            // A/B-откат: `LUMEN_NO_PUMP_GUARD=1` возвращает очередь до фикса —
            // для замера вклада стража на одной машине. Флаг читается один раз.
            fn pump_guard_disabled() -> bool {
                static DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
                *DISABLED.get_or_init(|| {
                    std::env::var_os("LUMEN_NO_PUMP_GUARD").is_some_and(|v| v != "0")
                })
            }
            let pump_busy = !pump_guard_disabled()
                && self.engine_thread.is_some()
                && self
                    .pump_task_inflight
                    .load(std::sync::atomic::Ordering::Acquire);
            if !pump_busy {
                self.pump_task_inflight
                    .store(true, std::sync::atomic::Ordering::Release);
                // Guard строится до постановки и переезжает в батч: флаг снимется,
                // даже если `route_task_js` бросит action, не вызвав его (в
                // состоянии движка нет `js` или поток уже завершается).
                let clear = PumpInflightGuard(Arc::clone(&self.pump_task_inflight));
                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                    let _clear = clear;
                    j.tick_timers();
                    j.pump_websockets();
                    j.pump_sse();
                    j.pump_media();
                    j.pump_workers();
                    j.pump_broadcast_channels();
                    j.pump_shared_workers();
                    // BUG-480 срез 4: доставка кросс-фреймовых postMessage в страницу.
                    j.pump_frame_messages();
                });
            }
            // THREAD-9: nav-запрос, поставленный скриптом страницы в этом тике, читает
            // сама движковая задача (после pump-батча — порядок прежний) и кладёт в
            // `js_nav_inbox`; блокирующего `query` на тик больше нет.
            self.queue_js_navigate_read();
            // ADR-016 M2.2c-2c/THREAD-2: value-returning nav/timer чтения через
            // `drain_query_js` (тот же non-blocking-when-busy паттерн, что канва/
            // scroll/история ниже). Под флагом (`LUMEN_ENGINE_THREAD=1`) читаются
            // `query`, отложенным на пасс, пока движковый поток занят rAF-тёрном
            // ИЛИ ещё не применённым relayout-job'ом (иначе `query` FIFO-serialize
            // за его хвостом — то, что THREAD-2 убирает); без флага (по умолчанию)
            // — прежний прямой `js.<read>()`, байт-идентично.
            if let Some(wakeup_epoch_ms) =
                self.drain_query_js(|j| j.take_timer_wakeup()).flatten()
            {
                let now_epoch_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs_f64() * 1000.0)
                    .unwrap_or(0.0);
                let delay_ms = (wakeup_epoch_ms - now_epoch_ms).max(0.0);
                let wakeup = std::time::Instant::now()
                    + std::time::Duration::from_millis(delay_ms as u64 + 1);
                next_wakeup = Some(wakeup);
            }
        }
        // Когда чтение `take_timer_wakeup` выше отложено (движковый поток занят,
        // rAF-ход в полёте или неприменённое relayout-задание), JS-побудка —
        // например, 2-мс re-arm помпы `fetch()` — остаётся непрочитанной в слоте.
        // Без короткого retry-дедлайна цикл паркуется на чужом far-дедлайне
        // (нативный тик ~3 с) и голодает весь JS-таймерный контур: WPT
        // execution-timing/122 ловил это как нарушение порядка скриптов —
        // in-order скрипт исполнялся раньше asap, потому что его fetch
        // «догнал» оба ответа одним помп-тиком после ~3-секундного сна.
        if self.js_present
            && (self.raf_turn_inflight()
                || self.engine_job_generation != self.engine_applied_generation
                || self
                    .engine_thread
                    .as_ref()
                    .is_some_and(|e| e.busy().is_some()))
        {
            let retry = std::time::Instant::now() + std::time::Duration::from_millis(2);
            next_wakeup = Some(next_wakeup.map_or(retry, |t| t.min(retry)));
        }
        // GAP-MEDIADECODE срез 10: a `<video>` resource-selection algorithm
        // (queued as a JS task, drained by `tick_timers()` above) enqueues a
        // GIF- or container-backed load into `pending_loads`/`pending_container_loads`
        // without ever requesting a repaint — those queues are only drained by
        // `RedrawRequested`'s `tick_video_gifs`/`tick_video_sessions` (GAP-MEDIADECODE
        // срез 7). Measured live (2026-09-20): a page whose only activity is
        // `<video autoplay>` parks in `ControlFlow::Wait` right after `loadstart`
        // — `networkState` stays `NETWORK_LOADING`/`readyState` stays `0` forever,
        // because nothing else ever triggers the one redraw that would drain the
        // queue. An unrelated redraw (scroll, resize, click) unblocks it, which is
        // exactly how this went unnoticed — every prior check happened to cause one.
        // `has_pending_video_load` (срез 11) is the tested half of this fix —
        // this call site itself stays untestable without a real `ActiveEventLoop`.
        if self.video_gif_store.has_pending_video_load() {
            self.request_redraw();
        }
        // Та же дыра для смены воспроизведения: `play()` после autoplay и
        // перезапуск `loop` идут из JS-таймеров выше, а таймер кадров
        // (`tick_video_sessions` → `schedule_video_redraw`) взводится только
        // внутри `RedrawRequested` и в конце ролика гаснет. Без этой
        // перерисовки видео стояло на одном кадре до движения мыши.
        if self.video_gif_store.take_playback_change() {
            self.request_redraw();
        }
        // BUG-480 срез 1: таймеры фреймов участвуют в WaitUntil наравне с
        // таймерами страницы, иначе setTimeout ребёнка срабатывает с задержкой
        // до следующего пробуждения по чужому источнику.
        for (_, fjs) in &frame_js_handles {
            if let Some(wakeup_epoch_ms) = fjs.take_timer_wakeup() {
                let now_epoch_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs_f64() * 1000.0)
                    .unwrap_or(0.0);
                let delay_ms = (wakeup_epoch_ms - now_epoch_ms).max(0.0);
                let wakeup = std::time::Instant::now()
                    + std::time::Duration::from_millis(delay_ms as u64 + 1);
                next_wakeup = Some(match next_wakeup {
                    Some(cur) => cur.min(wakeup),
                    None => wakeup,
                });
            }
        }
        // BUG-480 срез 8: конверты моста (кросс-фреймовые postMessage,
        // фасадные события/RunScript) не участвуют в WaitUntil сами по себе —
        // поставленный после затихания страницы конверт ждал бы случайного
        // пробуждения цикла (смоки срезов 6–8 это ловили стабильно). Пока
        // хоть один живой контекст имеет конверт «для себя», держим короткий
        // poll-дедлайн: получатель разберёт ящик на ближайшем тике пумпы.
        // Чистые чтения, без побочных эффектов; под движковым потоком страница
        // опрашивается через `drain_query_js` (THREAD-2: тем же non-blocking-
        // when-busy каналом, что остальные чтения — деградирует до прежнего
        // `js.map(read)` без движкового потока, байт-идентично).
        let transport_pending = frame_js_handles.iter().any(|(_, fjs)| fjs.frame_transport_pending())
            || self
                .drain_query_js(|j| j.frame_transport_pending())
                .unwrap_or(false);
        if transport_pending {
            let poll = std::time::Instant::now() + std::time::Duration::from_millis(2);
            next_wakeup = Some(next_wakeup.map_or(poll, |t| t.min(poll)));
        }
        // Скроллы, заказанные скриптом ранее в этом тике (таймеры, события,
        // promise-цепочки), обязаны лечь в layout ДО rAF-колбэков — те читают
        // scrollTop/scrollLeft через maybe_flush → collect по layout_box.
        // Запросы, поставленные самими rAF-колбэками, добирает второй вызов
        // на прежнем месте тика.
        self.drain_element_scroll_requests();
        // BUG-271: rAF pump — fire pending requestAnimationFrame batches from
        // the parked event loop WITHOUT forcing a repaint. A page that keeps an
        // rAF loop alive without touching DOM/canvas used to drive an
        // unconditional `request_redraw` chain in `RedrawRequested`: full
        // display-list rebuild + GPU paint at 60 fps (~1 busy core on a static
        // page, see BUG-271). Spec-wise a callback runs before the
        // *next* repaint — but when nothing was invalidated there is no repaint
        // to sync with, so batches fire here on a WaitUntil timer instead,
        // sharing the vsync gate (`last_raf_batch_ms`, RAF_MIN_INTERVAL_MS)
        // with `RedrawRequested` step 3.1 so the combined rate stays ≤60 Hz.
        // If a callback mutates the DOM we relayout and request a real paint,
        // so rAF-driven animations keep their 60 fps repaint cadence.
        // ADR-016 M2.2c-2d проектировала этот памп на блокирующий `route_query_js`
        // (`has_raf_pending`) вперемешку с `route_task_js` (`run_animation_frame`);
        // M2.3 заменила её ниже полностью lock-free веткой (`pump_raf_engine_thread`
        // + `raf_pending_lockfree`) до того, как блокирующий вариант был влит —
        // под флагом (`LUMEN_ENGINE_THREAD=1`) исполняется ТОЛЬКО код по `if`
        // ниже, не текст этого комментария. Без флага (по умолчанию) — ветка
        // `else` с прежними синхронными вызовами, байт-идентично.
        let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
        if self.engine_thread.is_some() {
            // ADR-016 M2.3 (flag on): async parked-loop rAF pump — the
            // counterpart of `RedrawRequested` Step 3.1/4. `pump_raf_engine_thread`
            // fires the batch off-thread (at most one turn in flight) and submits
            // an async relayout on a completed DOM-dirty turn, all lock-free —
            // never a blocking engine `query` that would stall the parked loop
            // behind the JS turn.
            let raf_due = now_ms - self.last_raf_batch_ms >= RAF_MIN_INTERVAL_MS;
            // SMIL keeps itself alive with a no-op rAF (see `_lumen_smil_wake`):
            // a batch that dirties nothing never reaches `RedrawRequested`, so
            // tick the timeline here too, before the batch fires.
            #[cfg(feature = "v8")]
            if raf_due && self.raf_pending_lockfree() {
                self.tick_smil((now_ms / 1000.0) as f32);
            }
            if self.pump_raf_engine_thread(raf_due, now_ms) {
                self.request_redraw();
            }
            // Keep the loop warm while rAF work remains: a batch is queued, or a
            // turn is still running whose dom-dirty must be re-checked when it
            // finishes. Peek lock-free (does not consume the pending flag).
            if self.frame_scan_retry {
                let retry = std::time::Instant::now() + std::time::Duration::from_millis(8);
                next_wakeup = Some(next_wakeup.map_or(retry, |t| t.min(retry)));
            }
            if self.raf_pending_lockfree() || self.raf_turn_inflight() {
                let due_in_ms = (self.last_raf_batch_ms + RAF_MIN_INTERVAL_MS - now_ms).max(0.0);
                let raf_wakeup = std::time::Instant::now()
                    + std::time::Duration::from_millis(due_in_ms as u64 + 1);
                next_wakeup = Some(next_wakeup.map_or(raf_wakeup, |t| t.min(raf_wakeup)));
            }
        } else {
            // Flag off (default): original synchronous pump, byte-identical.
            let raf_due = self
                .js_ctx
                .as_ref()
                .is_some_and(|j| j.has_raf_pending());
            let raf_dom_dirty = if raf_due && now_ms - self.last_raf_batch_ms >= RAF_MIN_INTERVAL_MS {
                if let Some(j) = self.js_ctx.as_ref() {
                    j.take_raf_pending();
                }
                self.last_raf_batch_ms = now_ms;
                let raf_ts = if self.deterministic.enabled { 0.0 } else { -1.0 };
                // Same reason as the engine-thread branch above.
                #[cfg(feature = "v8")]
                self.tick_smil((now_ms / 1000.0) as f32);
                if let Some(j) = self.js_ctx.as_ref() {
                    j.run_animation_frame(raf_ts);
                }
                self.js_ctx.as_ref().is_some_and(|j| j.take_dom_dirty())
            } else {
                false
            };
            if raf_dom_dirty {
                // FRAME-8: этот `take_dom_dirty()` — единственное потребление
                // страничного флага за этот тик (см. `raf_dom_dirty` выше) —
                // `redraw_requested.rs`'s собственная проверка того же флага
                // после него увидела бы уже `false`. Довесок здесь же, до
                // relayout, а не отдельный опрос.
                self.poll_dynamic_frames();
                // rAF callback changed the DOM — rebuild layout and paint for real.
                self.relayout_raf_dirty();
                self.request_redraw();
            }
            if self.js_ctx.as_ref().is_some_and(|j| j.has_raf_pending()) {
                let due_in_ms = (self.last_raf_batch_ms + RAF_MIN_INTERVAL_MS - now_ms).max(0.0);
                let raf_wakeup = std::time::Instant::now()
                    + std::time::Duration::from_millis(due_in_ms as u64 + 1);
                next_wakeup = Some(next_wakeup.map_or(raf_wakeup, |t| t.min(raf_wakeup)));
            }
        }
        // FRAME-1: rAF под-документов <iframe>/<frame> — до этого среза не
        // тикал вовсе (см. комментарий у объявления `frame_js_handles` выше),
        // из-за чего собственный `requestAnimationFrame`-цикл скрипта ребёнка
        // (JS-анимации, полифилы) никогда не получал ни одного кадра. Хэндлы
        // фреймов никогда не идут через engine-thread (тот же комментарий),
        // поэтому здесь один синхронный проход без ADR-016 M2.3-ветки —
        // аналог `else`-ветки страницы выше, БЕЗ её `self.engine_thread`
        // развилки. Гейт `now_ms - self.last_raf_batch_ms` — тот же таймер,
        // что у страницы: комбинированная страница+фреймы частота остаётся
        // ⩽60 Hz (BUG-271), а не по счётчику по каждому фрейму отдельно.
        let mut frame_raf_dirty: Vec<usize> = Vec::new();
        for (idx, fjs) in &frame_js_handles {
            if now_ms - self.last_raf_batch_ms < RAF_MIN_INTERVAL_MS || !fjs.has_raf_pending() {
                continue;
            }
            fjs.take_raf_pending();
            self.last_raf_batch_ms = now_ms;
            let raf_ts = if self.deterministic.enabled { 0.0 } else { -1.0 };
            fjs.run_animation_frame(raf_ts);
            if fjs.take_dom_dirty() {
                frame_raf_dirty.push(*idx);
            }
        }
        // FRAME-8: см. тот же довесок у `frame_dirty` выше — rAF ребёнка
        // мутирует его DOM ровно как любой другой его обработчик.
        if !frame_raf_dirty.is_empty() {
            self.poll_dynamic_frames();
        }
        // BUG-1807: тот же сдвиг состава от poll_dynamic_frames, что и у
        // frame_dirty выше — индексы сняты до него.
        frame_raf_dirty = frame_raf_dirty
            .into_iter()
            .filter_map(|old| reindex_frame(&self.frames, &frame_js_handles, old))
            .collect();
        // BUG-480 срез 25: тот же путь пересчёта, что у мутаций родителя/себя
        // выше — `refresh_frames` без гейта «размер/интерактив не менялись»
        // и с пересборкой display list страницы.
        for idx in frame_raf_dirty {
            self.refresh_frames(Some(idx));
        }
        for (_, fjs) in &frame_js_handles {
            if fjs.has_raf_pending() {
                let due_in_ms = (self.last_raf_batch_ms + RAF_MIN_INTERVAL_MS - now_ms).max(0.0);
                let raf_wakeup = std::time::Instant::now()
                    + std::time::Duration::from_millis(due_in_ms as u64 + 1);
                next_wakeup = Some(next_wakeup.map_or(raf_wakeup, |t| t.min(raf_wakeup)));
            }
        }
        // ADR-016 M2.2: apply any off-thread layout result the engine thread has
        // committed since the last iteration (no-op when the engine thread is off).
        self.poll_engine_commit();
        // BUG-935 S26: independent drain — see the method doc for why this
        // can't rely on the next `apply_relayout_result` call to pick the
        // queue up (there might not be one).
        #[cfg(feature = "v8")]
        self.drain_pending_lazy_image_reqs();
        // LOAD-1: свёрнутое окно не получает `RedrawRequested`, а `load` страницы,
        // отданной без ожидания картинок, не должен ждать показа окна.
        if self.pending_window_load.is_some() {
            // LOAD-1B: фреймы живой страницы загружаются после `RenderDone`; `load` ждёт их.
            if let Some(at) = self.drive_deferred_frames() {
                next_wakeup = Some(next_wakeup.map_or(at, |t| t.min(at)));
            }
            // LOAD-3A: без JS-хэндла блок выше не сработал — очередь всё равно надо опустошить,
            // иначе `load` ждал бы скрипты, которым негде исполниться.
            self.drive_async_scripts();
            // LOAD-7: картинка без ответа держит `load` только до дедлайна; его момент — в
            // WaitUntil. Просроченные URL до ошибки `apply_stream_intrinsic_sizes` ниже.
            if let Some(at) = self.expire_dead_images() {
                next_wakeup = Some(next_wakeup.map_or(at, |t| t.min(at)));
            }
            self.apply_stream_intrinsic_sizes();
            self.maybe_fire_window_load();
        }
        // ADR-016 M0.3 + M2.2: run the debounced transform-first-zoom relayout when
        // its deadline elapses; otherwise fold the deadline into the wakeup so the
        // parked loop wakes exactly then. When the engine thread is enabled, route
        // the (inherently async, no synchronous geometry consumer) zoom relayout
        // off the UI thread; otherwise fall back to the synchronous path. Either
        // path clears the pending state and (on apply) resets the preview to 1:1.
        self.sync_site_zoom();
        if let Some(deadline) = self.pending_zoom_relayout {
            if std::time::Instant::now() >= deadline {
                // Consume the debounce regardless of path so it fires once per
                // burst; the async path leaves the preview scale until the commit
                // lands, the sync path resets it immediately inside `relayout`.
                self.pending_zoom_relayout = None;
                if !self.submit_relayout_job() {
                    self.relayout();
                }
            } else {
                next_wakeup = Some(next_wakeup.map_or(deadline, |t| t.min(deadline)));
            }
        }
        // FONT-COALESCE: the coalesced FontLoaded relayout deadline — same
        // scheme as the zoom debounce above: fired → `submit_relayout_job`
        // (off-thread full pass, the `web_fonts` snapshot already holds the
        // whole batch); not yet → fold into `WaitUntil` so the loop wakes
        // exactly at the deadline.
        if let Some(deadline) = self.pending_font_relayout {
            if std::time::Instant::now() >= deadline {
                self.pending_font_relayout = None;
                if !self.submit_relayout_job() {
                    self.relayout();
                }
            } else {
                next_wakeup = Some(next_wakeup.map_or(deadline, |t| t.min(deadline)));
            }
        }
        // ADR-016 M2.2: while an off-thread job is in flight (submitted but not yet
        // applied), the parked winit loop would not wake on its own to pick up the
        // commit — arm a short poll deadline. Bounded by the always-landing newest
        // job (coalescing) so this clears promptly. A future slice can replace this
        // with an `EventLoopProxy` wake on commit.
        // THREAD-9 срез 6: клик ждёт ответа движка («не отменён ли») — тот же
        // короткий опрос, пока `click_proceed_inbox` не заберут.
        if self.engine_thread.is_some()
            && (self.engine_job_generation != self.engine_applied_generation
                || !self.pending_clicks.is_empty()
                || !self.pending_submits.is_empty())
        {
            let poll = std::time::Instant::now() + std::time::Duration::from_millis(4);
            next_wakeup = Some(next_wakeup.map_or(poll, |t| t.min(poll)));
        }
        // UX-CARET: wake exactly when the caret's blink phase flips (and
        // repaint if it did); nothing is scheduled while the caret is solid.
        if let Some(blink) = self.caret_next_wakeup() {
            next_wakeup = Some(next_wakeup.map_or(blink, |t| t.min(blink)));
        }
        // UX-STATUS-BUBBLE: delays and fades of the link-address bubble.
        if let Some(bubble) = self.status_bubble_next_wakeup() {
            next_wakeup = Some(next_wakeup.map_or(bubble, |t| t.min(bubble)));
        }
        // COMPAT-PANEL: вопрос «Заработало?» через 3 с после шага панели.
        if let Some(ask) = self.fix_panel_tick() {
            next_wakeup = Some(next_wakeup.map_or(ask, |t| t.min(ask)));
        }
        // COMPAT-FRUSTRATION: белый экран через 3 с, чип после паузы в наборе.
        if let Some(at) = self.frustration_tick() {
            next_wakeup = Some(next_wakeup.map_or(at, |t| t.min(at)));
        }
        // LOAD-2: дедлайн ожидания стилей `<head>` — черновик без медленных таблиц.
        if let Some(at) = self.stream_css_deadline_tick() {
            next_wakeup = Some(next_wakeup.map_or(at, |t| t.min(at)));
        }
        // BUG-1630: кадр живой анимации хрома — по таймеру, чтобы между кадрами
        // цикл доходил до `about_to_wait` (см. `chrome_anim_redraw_at`).
        // BUG-1637: то же для живой анимации/перехода страницы.
        if let Some(at) = self.page_anim_redraw_at {
            if std::time::Instant::now() >= at {
                self.page_anim_redraw_at = None;
                self.request_redraw();
            } else {
                next_wakeup = Some(next_wakeup.map_or(at, |t| t.min(at)));
            }
        }
        if let Some(at) = self.chrome_anim_redraw_at {
            if std::time::Instant::now() >= at {
                self.chrome_anim_redraw_at = None;
                self.request_redraw();
            } else {
                next_wakeup = Some(next_wakeup.map_or(at, |t| t.min(at)));
            }
        }
        match next_wakeup {
            Some(wakeup) => event_loop.set_control_flow(ControlFlow::WaitUntil(wakeup)),
            // BUG-271: no pending deadline — park the loop for real. Without
            // this reset a stale `WaitUntil` whose instant is already in the
            // past keeps waking the loop immediately (Poll-like spin): after
            // the last JS timer fired, `take_timer_wakeup()` returned `None`,
            // the old deadline stayed installed and the loop spun at ~20k
            // iterations/s, each doing several blocking JS round-trips
            // (~1.6 busy cores on lenta.ru with zero frames painted).
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }

        // ── Canvas 2D: upload dirty <canvas> bitmaps to the renderer ──────────
        // JS Canvas 2D draws into per-node CPU buffers (lumen_canvas::Context2D).
        // Each frame we drain the dirty buffers and register them under the same
        // `canvas:{nid}` key the display list emits, then request a repaint.
        // ADR-016 M2.2c-2d: canvas drain (value-returning) через `route_query_js`
        // (тот же паттерн, что nav/timer/nav-update выше). Под флагом
        // (`LUMEN_ENGINE_THREAD=1`) — блокирующий `query`, встающий в очередь
        // **после** уже отправленного pump-`task` (read-after-write сохранён);
        // без флага (по умолчанию) — `js.map(read)`, байт-идентично прежнему
        // `js_ctx.map(flush_canvas_updates)`. `unwrap_or_default` на `None` (нет
        // хэндла / состояние не зеркалировано / поток завершён) даёт пустой дренаж.
        // ADR-016 M2.3: `drain_query_js` defers this blocking read while a rAF
        // turn is inflight (would freeze the parked loop behind it); off the flag
        // it is byte-identical to the former direct `route_query_js`.
        let canvas_updates = self.drain_query_js(|j| j.flush_canvas_updates()).unwrap_or_default();
        if !canvas_updates.is_empty() {
            if let Some(r) = self.renderer.as_mut() {
                // BUG-428: ключ `canvas:{nid}` строит общий с headless-путём
                // `canvas_updates_as_images` — один источник истины формата.
                for (key, image) in canvas_updates_as_images(canvas_updates) {
                    if let Err(e) = r.register_image(key.clone(), image) {
                        eprintln!("Canvas: не зарегистрирован {key}: {e}");
                    }
                }
            }
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
        }

        // ── Houdini Paint API: bitmaps of `background-image: paint()` layers ──
        #[cfg(feature = "v8")]
        self.pump_paint_worklet();

        // ── FONTLOAD-6: script-constructed FontFace → rendering (BUG-467) ─────
        // A `new FontFace(...)` whose `.load()` validated while it was a member
        // of some `FontFaceSet` never reached `lumen_font::FontRegistry` before
        // this — text styled with its family kept using fallback fonts even
        // after `.status` became 'loaded'. The JS native
        // (`_lumen_register_scripted_font_face`) cannot register directly: the
        // registry mutation itself is thread-safe (`RwLock`-backed), but the
        // renderer refresh and relayout it must trigger are UI-thread-only
        // (ADR-016; BUG-976 is why not to cross that from the JS/engine
        // thread). So it only queues decoded bytes; drained here the same way
        // canvas updates are, and registered exactly like a background CSS
        // `@font-face` fetch's `LoadEvent::FontLoaded` handler does.
        let scripted_fonts =
            self.drain_query_js(|j| j.take_pending_scripted_font_faces()).unwrap_or_default();
        if !scripted_fonts.is_empty() {
            for (family, weight, style, bytes, descriptors) in scripted_fonts {
                // FONTLOAD-21: closes the FONTLOAD-17/20 gap — the shim now
                // bundles `new FontFace(family, source, descriptors)`'s
                // `ascentOverride`/`descentOverride`/`sizeAdjust`/
                // `lineGapOverride`/`variationSettings` into this queue entry
                // (parsed by `dom_core.rs::parse_scripted_font_face_descriptors`),
                // so a script-constructed face now respects the same five
                // descriptors a CSS-connected `@font-face` does.
                self.page_font_registry.register_from_bytes(
                    &family,
                    weight,
                    style,
                    &[],
                    bytes,
                    descriptors.ascent_override,
                    descriptors.descent_override,
                    descriptors.size_adjust,
                    descriptors.line_gap_override,
                    descriptors.variation_settings,
                );
            }
            if let Some(r) = self.renderer.as_mut() {
                r.set_font_provider(Some(
                    Arc::clone(&self.page_font_registry) as Arc<dyn lumen_core::FontProvider>,
                ));
            }
            self.relayout_chrome();
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
        }

        // ── History API: pushState/replaceState URL updates ───────────────────
        // Drain URL-update notifications from history.pushState/replaceState.
        // pushState adds a same-document back-stack entry; replaceState updates
        // the displayed URL only.  Neither triggers a page load.
        // ADR-016 M2.2c-2d: history pushState/replaceState drain через
        // `route_query_js` — собираем `updates` до `&mut self`-мутаций стека
        // навигации. Под флагом — `query` после pump-`task`; без флага —
        // байт-идентично прежнему `js.take_history_url_updates()`; `None` →
        // `unwrap_or_default` = пустой дренаж (как ветка `js_ctx == None`).
        #[cfg(feature = "v8")]
        {
            let updates = self.drain_query_js(|j| j.take_history_url_updates()).unwrap_or_default();
            // BUG-1700: the Navigation API only learns of a same-document entry
            // from the stacks the shell publishes, so a `pushState`/`replaceState`/
            // fragment navigation has to republish them (`entries()`, `currentEntry`,
            // `currententrychange`, `navigatesuccess` for the pushed entry).
            let mut pushed = false;
            let mut replaced = false;
            for (is_push, url, new_state_json) in updates {
                if is_push {
                    self.push_same_document_entry(url.clone(), new_state_json);
                    // BUG-1780: строго ПОСЛЕ снимка в `push_same_document_entry` —
                    // запись back-стека хранит свой (предыдущий) URL источника.
                    self.source.retarget_url(&url);
                    // BUG-1817: same-document URL — источник `Referer`; живая
                    // ячейка базы должна следовать за ним.
                    if let Some(env) = &self.frame_env {
                        env.page_base.retarget_url(&url);
                    }
                    pushed = true;
                } else {
                    // replaceState: update URL + state, no nav_back push.
                    self.current_history_state_json = new_state_json;
                    self.display_url = Some(url.clone());
                    self.source.retarget_url(&url);
                    if let Some(env) = &self.frame_env {
                        env.page_base.retarget_url(&url);
                    }
                    replaced = true;
                }
            }
            if pushed || replaced {
                self.commit_nav_state();
            }
            if pushed {
                self.fire_current_entry_change();
            }
            if pushed || replaced {
                self.fire_navigate_success();
            }
        }

        // ── History API: history.go(n) / back / forward traversal ─────────────
        // Drain JS-initiated traversal deltas and apply them to the real
        // nav_back/nav_fwd stacks (single authority). Collect first so the
        // immutable `js_ctx` borrow is released before the `&mut self` calls.
        // ADR-016 M2.2c-2d: history.go/back/forward traversal drain через
        // `route_query_js` — те же гарантии (query после pump-`task` под флагом;
        // байт-идентично `js_ctx.map(take_history_traversals)` без него), `None` →
        // пустой дренаж. Собираем до `&mut self`-мутаций (`navigate_by`).
        #[cfg(feature = "v8")]
        {
            let traversals = self.drain_query_js(|j| j.take_history_traversals()).unwrap_or_default();
            for delta in traversals {
                self.navigate_by(delta);
            }
        }

        // ── Navigation API: run pending intercept handler ──────────────────────
        if let Some(pending) = &mut self.pending_intercepted {
            let started = match pending {
                PendingIntercepted::Push { handler_started, .. }
                | PendingIntercepted::Replace { handler_started, .. }
                | PendingIntercepted::Back { handler_started, .. }
                | PendingIntercepted::Forward { handler_started, .. } => *handler_started,
            };
            if !started {
                // ADR-016 M2.2c-2b: изолированный fire-and-forget void-вызов
                // (следом — только мутация `pending`, без синхронного чтения JS),
                // поэтому маршрутизируем его off-UI-thread при включённом движковом
                // потоке; при выключенном (по умолчанию) — байт-идентичный
                // синхронный `js.eval_js`. Disjoint-borrow полей `engine_thread`/
                // `js_ctx` уживается с активным `&mut self.pending_intercepted`.
                route_eval_js(
                    self.engine_thread.as_ref(),
                    self.js_ctx.as_ref(),
                    "_lumen_run_navigate_handler()".to_owned(),
                );
                *pending = match pending {
                    PendingIntercepted::Push { url, .. } => PendingIntercepted::Push {
                        url: url.clone(),
                        handler_started: true,
                    },
                    PendingIntercepted::Replace { url, .. } => PendingIntercepted::Replace {
                        url: url.clone(),
                        handler_started: true,
                    },
                    PendingIntercepted::Back { .. } => PendingIntercepted::Back {
                        handler_started: true,
                    },
                    PendingIntercepted::Forward { .. } => PendingIntercepted::Forward {
                        handler_started: true,
                    },
                };
            }
        }

        // ── Navigation API: drain queued navigation requests ─────────────────
        // Shell is the single authority for `navigation.navigate()` / `back()` /
        // `forward()` / `traverseTo()`. Each entry is `(action_code, url, key, data)`.
        #[cfg(feature = "v8")]
        {
            // ADR-016 M2.2c-2c (остаток): nav-update drain через `route_query_js`
            // (тот же паттерн, что nav/timer в `about_to_wait`). Под флагом —
            // блокирующий `query` после уже отправленных `task`; без флага —
            // байт-идентично прежнему `js_ctx.map(take_nav_updates)`. `None`
            // (нет UI-хэндла / состояние не зеркалировано / поток завершён) →
            // `unwrap_or_default` даёт пустой дренаж, как и прежняя ветка `None`.
            let navs = self.drain_query_js(|j| j.take_nav_updates()).unwrap_or_default();
            for (action_code, url, key, data) in navs {
                match action_code {
                    0 if !url.is_empty() => self.navigate_to(PageSource::url(url)),
                    1 if !url.is_empty() => self.navigate_replace(PageSource::url(url)),
                    2 => self.navigate_back(),
                    3 => self.navigate_forward(),
                    4 => self.navigate_to_key(&key),
                    5 => self.reload(),
                    6 => {
                        let parsed: serde_json::Value =
                            serde_json::from_str(&data).unwrap_or_default();
                        let new_url = parsed
                            .get("url")
                            .and_then(|v| v.as_str())
                            .unwrap_or(&url)
                            .to_string();
                        let state = parsed
                            .get("state")
                            .and_then(|v| v.as_str())
                            .unwrap_or("null")
                            .to_string();
                        let title = parsed
                            .get("title")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        if let Some(pending) = self.pending_intercepted.take() {
                            // The handler need not return a URL: the entry is then
                            // the one `navigate()` asked for.
                            let new_url = match &pending {
                                PendingIntercepted::Push { url: asked, .. }
                                | PendingIntercepted::Replace { url: asked, .. }
                                    if new_url.is_empty() => asked.clone(),
                                _ => new_url,
                            };
                            match pending {
                                PendingIntercepted::Push { .. }
                                | PendingIntercepted::Replace { .. }
                                | PendingIntercepted::Back { .. }
                                | PendingIntercepted::Forward { .. } => {
                                    if matches!(pending, PendingIntercepted::Push { .. }) {
                                        self.push_same_document_entry(new_url.clone(), state.clone());
                                    } else {
                                        self.display_url = Some(new_url.clone());
                                        self.current_history_state_json = state.clone();
                                    }
                                    // BUG-1780: same-document URL и здесь — URL документа;
                                    // для push строго после снимка записи (см. дренаж pushState).
                                    self.source.retarget_url(&new_url);
                                    if let Some(env) = &self.frame_env {
                                        env.page_base.retarget_url(&new_url);
                                    }
                                    if let Some(t) = title {
                                        self.title = Some(t.clone());
                                        if let Some(w) = self.window.as_ref() {
                                            w.set_title(&window_title(Some(&t)));
                                        }
                                    }
                                    self.commit_nav_state();
                                    self.fire_navigate_success();
                                    self.fire_current_entry_change();
                                }
                            }
                        }
                    }
                    7 => {
                        self.pending_intercepted.take();
                        self.fire_navigate_error();
                    }
                    _ => {}
                }
            }
        }

        // UA-picker requests (HTML LS §4.10.5.1.14 `showPicker()`): open the
        // matching native picker — select dropdown, color/date picker, file
        // dialog — which is also what flips `:open` for the element.
        //
        // This drain MUST run before `drain_automation_commands` below: a
        // `showPicker()` queued by the previous script turn and a click
        // arriving in the same frame have to keep program order — picker
        // opens first, then the click sees it open and closes it (WPT
        // `input-element-pseudo-open*.optional.html` asserts `:open` right
        // after `test_driver.click`).
        #[cfg(feature = "v8")]
        {
            let picker_reqs =
                self.drain_query_js(|j| j.take_picker_requests()).unwrap_or_default();
            for raw in picker_reqs {
                self.show_picker_for(lumen_dom::NodeId::from_raw(raw));
            }
        }

        // ── Automation commands (SDC-1b/SDC-2) ──────────────────────────────────────
        // Drain external commands (BiDi/MCP/graphic_tests) and route to shell actions.
        // Each request already carries the reply sender for its specific caller
        // (SDC-2) — no more fan-out through one shared, unread channel.
        self.drain_automation_commands(event_loop);

        // Re-check queued `Wait` requests once per frame — never block the
        // event loop on a wait (see `PendingWait` doc comment for why).
        if !self.pending_waits.is_empty() {
            let now = std::time::Instant::now();
            let drained = std::mem::take(&mut self.pending_waits);
            let mut still_pending = Vec::with_capacity(drained.len());
            for pending in drained {
                if self.check_wait_condition(&pending.cond) {
                    // BUG-438: a `DocumentReady`/`NetworkIdle` wait can resolve
                    // `true` because the navigation settled in a network/HTTP
                    // error (BUG-308's `load_failed` early-out), not because a
                    // document actually loaded. Reporting `Ack` there is
                    // exactly the "navigate/wait both say success but the
                    // previous document is still showing" bug — surface the
                    // real failure instead, the same way a wait timeout does.
                    let settled_error = matches!(
                        pending.cond,
                        WaitCondition::DocumentReady | WaitCondition::NetworkIdle
                    ) && self.load_failed;
                    if settled_error {
                        let _ = pending.reply_tx.send(AutomationReply::Error(format!(
                            "navigation failed: {}",
                            self.load_error_message.as_deref().unwrap_or("load error")
                        )));
                    } else {
                        let _ = pending.reply_tx.send(AutomationReply::Ack);
                    }
                } else if now >= pending.deadline {
                    let _ = pending.reply_tx.send(AutomationReply::Error(format!(
                        "wait timeout: {:?}",
                        pending.cond
                    )));
                } else {
                    still_pending.push(pending);
                }
            }
            self.pending_waits = still_pending;
            // BUG-1633: срок `wait` будит цикл не сам — иначе на тихой странице
            // `ControlFlow::Wait` держит ответ «wait timeout» до ближайшего события.
            if let Some(deadline) = self.pending_waits.iter().map(|w| w.deadline).min() {
                match event_loop.control_flow() {
                    ControlFlow::Poll => {}
                    ControlFlow::WaitUntil(t) => {
                        event_loop.set_control_flow(ControlFlow::WaitUntil(t.min(deadline)));
                    }
                    ControlFlow::Wait => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
                }
            }
        }

        // UX-LOADING: спиннер вкладки и кнопка «Остановить» следуют за `nav_start`.
        if self.chrome_loading_shown != self.nav_start.is_some() {
            self.chrome_loading_shown = self.nav_start.is_some();
            self.relayout_chrome_host();
            self.request_redraw();
        }

        // BUG-1145: ответы движкового потока на eval и сроки ожидания. Приход
        // ответа будит цикл сам (`AutomationWake`), а срок — нет, поэтому
        // ближайший вкладываем в уже выставленный `ControlFlow`.
        if !self.pending_evals.is_empty() {
            let now = std::time::Instant::now();
            let engine = self.engine_thread.as_ref();
            let loading = self.nav_start.is_some();
            let mut relayout_needed = false;
            self.pending_evals.retain(|pending| match pending.poll(now, loading, || engine.and_then(|e| e.busy())) {
                Some(reply) => {
                    // MCP-TOTAL-S2e: `EvalScoped` relayouts at the reply point,
                    // and only on a successful eval — same rule as headless.
                    relayout_needed |= pending.relayout && matches!(reply, AutomationReply::Eval(_));
                    let _ = pending.reply_tx.send(reply);
                    false
                }
                None => true,
            });
            if relayout_needed {
                self.relayout();
                self.request_redraw();
            }
            if let Some(deadline) = self.pending_evals.iter().map(PendingEval::deadline).min() {
                match event_loop.control_flow() {
                    ControlFlow::Poll => {}
                    ControlFlow::WaitUntil(t) => {
                        event_loop.set_control_flow(ControlFlow::WaitUntil(t.min(deadline)));
                    }
                    ControlFlow::Wait => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
                }
            }
        }

        // Ph3 pointer-events-l3: flush any `CursorMoved` samples queued this
        // tick as one coalesced `pointermove` — Pointer Events L3 §4.1. Runs
        // once per `about_to_wait` iteration (roughly once per frame); a fast
        // mouse can queue several samples between paints, all folded into a
        // single dispatch with the rest exposed via `getCoalescedEvents()`.
        #[cfg(feature = "v8")]
        self.flush_pointer_moves();

        // ── Native input injection (ADR-007 §8C) ─────────────────────────────
        // Drain injected commands and route through the same dispatch path as
        // real OS events so events have isTrusted=true.
        let injected: Vec<input::InputCommand> = self.input_rx.drain();
        for cmd in injected {
            match cmd {
                input::InputCommand::Click { x, y } => {
                    self.handle_click_at_automation(x, y);
                }
                input::InputCommand::TypeText { text } => {
                    let chars: Vec<char> = text.chars().collect();
                    for ch in chars {
                        self.inject_char(ch);
                    }
                }
                input::InputCommand::MouseMove { x, y } => {
                    self.dispatch_mouse_move(x, y);
                }
                input::InputCommand::Scroll { x, y } => {
                    self.scroll_x = clamp_scroll(x, self.max_scroll_x());
                    self.scroll_y = clamp_scroll(y, (self.content_height - self.viewport_height_css()).max(0.0));
                    self.issue_scroll_command();
                    if let Some(w) = self.window.as_ref() {
                        w.request_redraw();
                    }
                }
                input::InputCommand::KeyDown { code } => {
                    self.inject_special_key(&code);
                }
            }
        }

        // Pointer Events L3 §4.1: flush pointer-move samples buffered this
        // tick (real `CursorMoved` + injected `MouseMove`) as one coalesced
        // `pointermove`/`mousemove` dispatch. Safety-net flush point: press/
        // release/enter/leave dispatch sites flush eagerly for ordering, but a
        // plain move with no state change only reaches JS here.
        #[cfg(feature = "v8")]
        self.flush_pointer_moves();

        // Download manager: drain completion events from background threads.
        self.downloads.poll();
        self.poll_update_ui();

        self.poll_page_translation();

        // UX-IMPORT: drain the background profile-import thread, if running.
        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if let Some(summary) = self.import_manager.poll(
            &self.bookmarks,
            &self.history_store,
            password_store::global(),
            now_unix,
        ) {
            eprintln!("[import] готово: {summary}");
            notification::show_os_notification("Импорт из браузера", &summary);
            self.refresh_bookmarks();
            self.request_redraw();
        }

        // _lumen_network_download(url, filename): start downloads requested by
        // page scripts / <a download>. Relative URLs are resolved against the
        // active document URL.
        {
            let reqs = lumen_js::download_bindings::take_download_requests();
            if !reqs.is_empty() {
                let base = self.current_display_url().to_owned();
                for req in reqs {
                    let abs = lumen_core::url::Url::parse(&base)
                        .and_then(|b| b.resolve(&req.url))
                        .map(|u| u.to_string())
                        .unwrap_or(req.url);
                    self.downloads.start_url_download(abs, req.filename);
                }
                self.request_redraw();
            }
        }

        // _lumen_log_network_request(method, url, status, duration_ms): fold
        // JS-logged requests into the shared NetworkLog so they appear in the
        // DevTools Network panel / inspector Network tab (CC-9).
        {
            let recs = lumen_js::network_log_bindings::take_network_log_records();
            if !recs.is_empty() {
                for r in recs {
                    self.network_panel
                        .record_js_request(&r.method, &r.url, r.status, r.duration_ms);
                }
                if self.network_panel.visible || self.privacy.visible {
                    self.relayout_chrome_host();
                }
                self.request_redraw();
            }
        }

        // §12.3 Read-later: drain completed background page fetches and persist.
        while let Ok((url, title, html)) = self.read_later_rx.try_recv() {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let _ = self.read_later_store.save(&url, &title, &html, "", &[], now);
            self.refresh_read_later();
            self.request_redraw();
        }

        // Web Notifications API: deliver pending OS notifications queued by JS.
        // ADR-016 M2.2d: value-drain через `route_query_js` (под флагом — off-UI-thread
        // `query`; без флага — байт-идентично прежнему `js.take_notification_requests()`).
        for (title, body) in self.drain_query_js(|j| j.take_notification_requests()).unwrap_or_default()
        {
            // UX-PARTITION-8: след уведомления в профиле, чтобы «Очистить»
            // данные сайта его находило.
            if let Some(origin) = self.source.origin_str() {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64);
                let _ = self.notifications_store.show(&origin, &title, &body, None, "", None, now);
            }
            notification::show_os_notification(&title, &body);
        }

        // UX-PERMISSIONS-2: `Notification.requestPermission()` asks for a decision.
        // A saved answer settles the page at once, otherwise the popover opens
        // and the click on its allow/deny button settles it (chrome_ui).
        for raw in self.drain_query_js(|j| j.take_permission_requests()).unwrap_or_default() {
            // UX-USER-ACTIVATION: a prompt raised without a user gesture is
            // answered from a saved decision only; undecided → `default`,
            // the popover never opens for it.
            let (name, gesture) = match raw.strip_suffix(lumen_js::notifications_bindings::NO_GESTURE_SUFFIX) {
                Some(name) => (name, false),
                None => (raw.as_str(), true),
            };
            let Some(kind) = panels::permission_panel::PermissionKind::from_page_name(name) else {
                continue;
            };
            if !gesture {
                self.settle_page_permission(kind, self.permission.state_for(kind));
                continue;
            }
            match self.permission.request(kind) {
                Some(state) => self.settle_page_permission(kind, state),
                None => {
                    self.relayout_chrome_host();
                    self.request_redraw();
                }
            }
        }

        // PRISM-21: an `autoplay` start the site permission blocked drained
        // here comes from the ACTIVE tab's runtime (queues are per context), so
        // the bar always belongs to the page the user is looking at.
        let autoplay_blocks = self.drain_query_js(|j| j.take_autoplay_blocks()).unwrap_or_default();
        if self.autoplay_bar.note_blocked(!autoplay_blocks.is_empty()) {
            self.relayout_chrome_host();
            self.request_redraw();
        }

        // window.open() popup requests: each entry opens a new tab and navigates it
        // to the requested URL.  Executed after the page render so the current tab
        // stays visible while the new tab loads.
        // ADR-016 M2.2d: value-drain через `route_query_js`.
        {
            // BUG-1268: while an automation-driven navigation is in flight the
            // popup requests are left in the runtime: the document that queued
            // them is either about to be replaced (its requests die with it) or
            // still loading, and a popup opened now takes the foreground, so the
            // pending `wait` would report the popup's load error (or its
            // readiness) as the verdict of the navigation it was waiting for.
            let popups = if self.automation_tab.is_some() && self.nav_start.is_some() {
                Vec::new()
            } else {
                self.drain_query_js(|j| j.take_window_open_requests()).unwrap_or_default()
            };
            // BUG-1212: read ONCE, before the loop below can switch tabs.
            // Every popup drained here was queued by the SAME synchronous
            // script tick on the SAME calling tab — two `window.open()`
            // calls back to back share one real opener. Reading this inside
            // the loop (the pre-fix code did) is only correct for the FIRST
            // iteration: `open_new_tab()`/`switch_tab()` below move
            // `self.tab_strip.active` to the just-created popup, so a second
            // request in the same batch would pick up the FIRST popup's tab
            // id as its "opener" instead of the real one.
            let opener_tab_id = self.tab_strip.tabs[self.tab_strip.active].id as u32;
            for (url, target, _width, _height, token, no_opener, blocked) in popups {
                if blocked {
                    // UX-USER-ACTIVATION: `window.open()` already returned
                    // `null`; remember it for the indicator, open nothing.
                    self.blocked_popups.entry(opener_tab_id as usize).or_default().push(url);
                    self.relayout_chrome_host();
                    self.request_redraw();
                    continue;
                }
                // GAP-NAVCTX срез 1 (BUG-884): `open("javascript:...")` must run
                // the code (in the OPENER's context, per HTML LS §7.4.5) rather
                // than reach the network layer, which today rejects `javascript:`
                // as an unsupported scheme. Evaluated BEFORE `open_new_tab()`
                // switches `self.js_ctx` away from the opener.
                let popup_code = javascript_url_code(&url).map(|code| self.eval_javascript_url(code));
                // BUG-293: resolve `file://` popups to a `PageSource::File` (load
                // from disk) rather than the http-only network path. Read the
                // opener's scheme from `self.source` BEFORE `open_new_tab()`
                // resets it, so the web→file security check sees the real opener.
                let resolved = if let Some(completion) = popup_code {
                    Ok(match completion {
                        Some(html) => PageSource::Static { html, url: "about:blank".to_owned() },
                        None => PageSource::AboutBlank,
                    })
                } else if url.is_empty() {
                    Ok(PageSource::AboutBlank)
                } else if let Some((upgraded, uir)) = self.window_open_navigate_to_gate(&url) {
                    resolve_js_navigation(&upgraded, &self.source).map(|s| s.with_uir_header(uir))
                } else {
                    Err("blocked by CSP navigate-to".to_owned())
                };
                // GAP-NAVCTX срез 4 (BUG-797): opener's tab id — now read ONCE
                // above the loop (BUG-1212) instead of here, so a second
                // popup in the same batch does not pick up the first popup's
                // tab id as its opener.
                // GAP-NAVCTX срез 14 (BUG-883): `_self` (HTML LS §7.3.2) means
                // "navigate THIS browsing context", not "open a browsing
                // context" — before this slice it fell through to the
                // unnamed-target branch below and minted a brand new tab for
                // every `_self` call. Checked first so it also short-circuits
                // the named-target lookup (an opener navigating itself is
                // never a name lookup, even if a stray `name` argument was
                // also passed — `_self` as `target` wins per spec).
                let is_self_target = target.eq_ignore_ascii_case("_self");
                // GAP-NAVCTX срез 13 (BUG-883): a named target (neither empty
                // nor the shim's `_blank` default, HTML LS §7.3.2) first
                // looks for an already-open tab with that `window.name` —
                // same rule срез 12 already applies to `<a target=…>`; before
                // this slice `window.open(url, name)` always minted a new tab
                // even when an earlier call with the same `name` was still
                // open (`PopupRequest::target` was captured but never read).
                let is_named_target = !is_self_target && !target.is_empty()
                    && !target.eq_ignore_ascii_case("_blank");
                let reuse_tab = if is_named_target { self.find_tab_by_window_name(&target) } else { None };
                let new_tab_id = if is_self_target {
                    // No context switch at all — `self.tab_strip.active` is
                    // already the opener; `navigate_to()` below runs against
                    // it in place, the same tab id it already had.
                    opener_tab_id
                } else if let Some(tab_idx) = reuse_tab {
                    // Navigating an EXISTING browsing context sets no new
                    // `opener` — only *creating* one does (same rule as
                    // click.rs's reuse branch).
                    self.switch_tab(tab_idx);
                    self.tab_strip.tabs[self.tab_strip.active].id as u32
                } else {
                    self.open_new_tab();
                    self.tab_strip.tabs[self.tab_strip.active].id as u32
                };
                lumen_js::window_messaging::resolve_token(token, new_tab_id);
                if is_named_target {
                    // Re-armed on every reuse too: each navigation gets a
                    // fresh JS runtime with no in-place global to carry the
                    // old `window.name` on, so a second reuse would
                    // otherwise find nothing (mirrors срез 12's
                    // `arm_pending_window_name` call in click.rs).
                    lumen_js::window_messaging::arm_pending_window_name(target.clone());
                }
                // `_self` navigates the opener's OWN context — there is no
                // second context to link an `opener` to, same as the reuse
                // branch above.
                let install_opener = !is_self_target && reuse_tab.is_none() && !no_opener;
                match resolved {
                    Ok(source) => {
                        // GAP-NAVCTX срез 5 (BUG-797): armed here, right
                        // before the call whose `run_scripts_with_dom` will
                        // consume it — closes the ordering gap the eval below
                        // used to leave open for a synchronous top-of-page
                        // `opener.postMessage()` (see
                        // `window_messaging::arm_pending_opener`).
                        //
                        // GAP-NAVCTX срез 11 (BUG-797): `noopener`/`noreferrer`
                        // in `window.open()`'s `features` argument (HTML LS
                        // §7.2.2.1) skip arming entirely — same carve-out
                        // `click.rs`/`frame_links.rs` already apply to
                        // `rel=noopener`/`rel=noreferrer` on `<a target=_blank>`.
                        if install_opener {
                            lumen_js::window_messaging::arm_pending_opener(new_tab_id, opener_tab_id);
                        }
                        self.navigate_to(source);
                    }
                    Err(reason) => eprintln!("window.open заблокирован: {reason}"),
                }
                // Fallback install (idempotent — same values) for a popup
                // document with no scripts at all, which never reaches
                // `run_scripts_with_dom`'s runtime creation and so never
                // consumes the armed pair above; also delivers anything
                // already queued for this tab (e.g. the opener posted before
                // yielding).
                //
                // GAP-NAVCTX срез 11 (BUG-797): `_lumen_install_opener` is
                // skipped under `noopener`/`noreferrer` — nothing was armed
                // above, and installing anyway would resurrect the opener
                // link the feature asked to sever. `_lumen_window_pump_messages`
                // still runs unconditionally: it delivers ordinary
                // `postMessage` calls the OPENER makes on the `WindowProxy`
                // stub `window.open()` returned it, a channel `noopener` does
                // not touch (only the POPUP's `window.opener` is nulled).
                //
                // GAP-NAVCTX срез 13 (BUG-883): `install_opener` is also
                // `false` on a tab reuse — nothing was armed above either,
                // for the same "navigating, not creating" reason.
                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                    if install_opener {
                        j.eval_js(&format!("_lumen_install_opener({new_tab_id}, {opener_tab_id});"));
                    }
                    j.eval_js(&format!("_lumen_window_pump_messages({new_tab_id});"));
                });
            }
        }

        // GAP-NAVCTX срез 4 (BUG-797): deliver window.opener/postMessage
        // envelopes queued since the last tick against every tab's OWN
        // runtime — the active one via `route_task_js` (may route to the
        // engine thread under the flag), every parked one directly, the same
        // way `switch_tab` already reaches into a backgrounded tab's
        // `PageSnapshot::js_ctx` to run a GC pass.
        {
            let active_id = self.tab_strip.tabs[self.tab_strip.active].id as u32;
            route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                j.eval_js(&format!(
                    "if(typeof _lumen_window_pump_messages==='function')_lumen_window_pump_messages({active_id});"
                ));
            });
            for (&tab_id, snap) in self.bg_tabs.iter() {
                if let Some(js) = snap.js_ctx.as_ref() {
                    js.eval_js(&format!(
                        "if(typeof _lumen_window_pump_messages==='function')_lumen_window_pump_messages({tab_id});"
                    ));
                }
            }
        }

        // GAP-NAVCTX срез 15 (BUG-883): a backgrounded tab's own runtime is a
        // live V8 isolate on its own thread (`v8_thread_main`) the whole time
        // it sits in `self.bg_tabs` — parking never stopped it, it just never
        // got ticked. `switch_tab`'s GC pass and the postMessage pump right
        // above already prove `eval_js` on a parked `PageSnapshot::js_ctx` is
        // safe without bringing the tab to the foreground; this applies the
        // same call to the timer/pump surface `frame_js_handles` above already
        // drains for sub-documents, so a backgrounded opener's `setTimeout`/
        // `setInterval`/sockets/workers/broadcast channels keep running
        // instead of freezing until the tab is revisited. No visibility-based
        // throttling (HTML LS §8.1's ≥1000 ms clamp for hidden documents) —
        // out of this slice's scope, tracked as a follow-up, not a regression
        // (nothing throttled backgrounded timers before this slice either).
        // DOM mutations this produces are not relaid out here — the tab is
        // not on screen — `switch_tab` picks up `take_dom_dirty()` on restore.
        for snap in self.bg_tabs.values() {
            if let Some(js) = snap.js_ctx.as_ref() {
                // COMPAT-HANG этап 2: помпы фоновой вкладки — detached; раньше
                // `tick_timers` исполнял её таймеры синхронно на UI-потоке, и
                // зависший `while(1)` в setInterval замораживал весь браузер.
                js.pump_detached(false);
                if let Some(wakeup_epoch_ms) = js.take_timer_wakeup() {
                    let now_epoch_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs_f64() * 1000.0)
                        .unwrap_or(0.0);
                    let delay_ms = (wakeup_epoch_ms - now_epoch_ms).max(0.0);
                    let wakeup = std::time::Instant::now()
                        + std::time::Duration::from_millis(delay_ms as u64 + 1);
                    next_wakeup = Some(match next_wakeup {
                        Some(cur) => cur.min(wakeup),
                        None => wakeup,
                    });
                }
            }
        }

        // Fullscreen API: apply OS fullscreen on requestFullscreen() / exitFullscreen().
        // ADR-016 M2.2d: value-drain через `route_query_js`.
        #[cfg(feature = "v8")]
        for (enter, nid) in self.drain_query_js(|j| j.take_fullscreen_requests()).unwrap_or_default()
        {
            self.fullscreen_nid = if enter { Some(nid) } else { None };
            let target = if enter {
                Some(winit::window::Fullscreen::Borderless(None))
            } else {
                None
            };
            // Apply the OS mode and capture the pre-toggle physical size; the
            // borrow of `self.window` ends with the `map`, so the &mut call
            // to `arm_fullscreen_resize` below does not conflict.
            let prev = self.window.as_ref().map(|w| {
                w.set_fullscreen(target);
                w.inner_size()
            });
            if let Some(prev) = prev {
                self.arm_fullscreen_resize(prev);
            }
        }

        // BUG-167: once the OS has applied a fullscreen toggle, reconcile the
        // page viewport to the new window size (resize + relayout). No-op unless
        // a toggle is pending.
        self.poll_fullscreen_resize();

        // Pointer Lock API (W3C Pointer Lock L2 §4): apply pending OS cursor grab.
        // JS calls requestPointerLock() / exitPointerLock() → queues a grab change
        // → shell applies it here via winit.  Locked falls back to Confined on
        // platforms (e.g. Wayland) that don't support true cursor lock.
        #[cfg(feature = "v8")]
        if let (Some(grab), Some(window)) = (
            lumen_js::pointer_lock::take_pending_grab(),
            self.window.as_ref(),
        ) {
            if grab {
                let _ = window.set_cursor_grab(CursorGrabMode::Locked)
                    .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined));
                window.set_cursor_visible(false);
            } else {
                let _ = window.set_cursor_grab(CursorGrabMode::None);
                window.set_cursor_visible(true);
            }
        }

        // CC-7 / P3-pip: Video and Document Picture-in-Picture — open/close the
        // real OS floating window. Drained from the process-global queue fed
        // by `_lumen_pip_enter` / `_lumen_pip_exit` / `_lumen_pip_request_window`
        // (see `lumen_js::pip_bindings`).
        for req in lumen_js::pip_bindings::take_pip_requests() {
            use lumen_js::pip_bindings::PipRequest;
            use panels::pip_os_window::PipAction;
            match req {
                PipRequest::Enter { nid } => match self.pip_controller.on_enter(nid) {
                    PipAction::Open(nid) => self.open_pip_os(event_loop, nid),
                    PipAction::Close => self.close_pip_os(),
                    PipAction::None => {}
                },
                PipRequest::Exit { .. } => match self.pip_controller.on_exit() {
                    PipAction::Open(nid) => self.open_pip_os(event_loop, nid),
                    PipAction::Close => self.close_pip_os(),
                    PipAction::None => {}
                },
                PipRequest::OpenDocument { width, height } => {
                    self.open_pip_os_document(event_loop, width, height);
                }
            }
        }

        // Document Picture-in-Picture (slice 1) — open/close the real OS floating
        // window. Drained from the process-global queue fed by
        // `_lumen_docpip_request_window` / `_lumen_docpip_close` (see
        // `lumen_js::documentpip_bindings`).
        for req in lumen_js::documentpip_bindings::take_docpip_requests() {
            use lumen_js::documentpip_bindings::DocPipRequest;
            use panels::doc_pip_os_window::DocPipAction;
            let action = match req {
                DocPipRequest::Open { width, height } => self.doc_pip_controller.on_open(width, height),
                DocPipRequest::Close => self.doc_pip_controller.on_close(),
                DocPipRequest::SetContent(html) => {
                    if let Some(pip) = self.doc_pip_os.as_mut() {
                        pip.content_html = html;
                    }
                    self.render_doc_pip_os();
                    DocPipAction::None
                }
            };
            match action {
                DocPipAction::Open { width, height } => self.open_doc_pip_os(event_loop, width, height),
                DocPipAction::Close => self.close_doc_pip_os(),
                DocPipAction::None => {}
            }
        }

        // Print API: window.print() exports current document as PDF (W-2).
        // ADR-016 M2.2d: value-drain через `route_query_js`.
        #[cfg(feature = "v8")]
        for req in self.drain_query_js(|j| j.take_print_requests()).unwrap_or_default()
        {
            self.handle_print_request(&req);
        }

        // Focus management (HTML LS §6.6.3): apply focus changes requested by JS via
        // _lumen_request_focus / _lumen_request_blur — `element.focus()`/`blur()`
        // (BUG-381) as well as the older showModal() / close() pair.
        #[cfg(feature = "v8")]
        self.drain_js_focus_requests();

        // CSS View Transitions API: drain snapshot/animation events from JS.
        // ADR-016 M2.2d: value-drain через `route_query_js`.
        #[cfg(feature = "v8")]
        {
            let events = self.drain_query_js(|j| j.take_view_transition_events()).unwrap_or_default();
            for event in events {
                match event {
                    ViewTransitionEvent::Begin => {
                        // Capture current display list as the "before" snapshot.
                        // The update callback may be asynchronous, so `End` can come
                        // frames later: until it does the snapshot is held at full
                        // opacity (`-inf` elapsed), not aged out from epoch 0.
                        self.view_transition = Some(ViewTransitionState {
                            old_dl: self.display_list.clone(),
                            start_ms: f64::INFINITY,
                            duration_ms: crate::view_transition::DEFAULT_DURATION_MS,
                            easing: lumen_layout::TimingFunction::Linear,
                        });
                    }
                    ViewTransitionEvent::End => {
                        // Callback finished — relayout picks up DOM mutations,
                        // then the render step blends old_dl (fading out) over
                        // the new display list.
                        let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
                        if let Some(vt) = &mut self.view_transition {
                            vt.start_ms = now_ms;
                        }
                        self.relayout();
                        // Author `animation-duration`/`-timing-function` on
                        // `::view-transition-old(root)` — read after the
                        // callback's DOM mutation, like the spec's new state.
                        let (duration_ms, easing) = self.view_transition_author_params();
                        if let Some(vt) = &mut self.view_transition {
                            vt.duration_ms = duration_ms;
                            vt.easing = easing;
                        }
                        if let Some(w) = self.window.as_ref() {
                            w.request_redraw();
                        }
                    }
                    ViewTransitionEvent::Cancel => {
                        // Transition was cancelled — abort the animation.
                        self.view_transition = None;
                    }
                }
            }
        }

        // DevTools console: drain JS console.log/warn/error messages into the panel.
        // ADR-016 M2.2d: value-drain через `route_query_js`.
        {
            let msgs = self.drain_query_js(|j| j.take_console_messages()).unwrap_or_default();
            if !msgs.is_empty() {
                // PERF-6: record page `console.error(...)` calls as health signals.
                if health_log::is_enabled() {
                    let url = self.source.describe();
                    for (level, text) in &msgs {
                        if *level == 2 {
                            health_log::log_console_error(&url, text);
                        }
                    }
                }
                self.devtools_console.push_batch(msgs);
                if self.devtools_console.visible {
                    self.relayout_chrome_host();
                    self.request_redraw();
                }
            }
        }

        // Console вложенных документов: у каждого фрейма свой JS-рантайм со
        // своим буфером `console_messages`, и до этого среза он никто не
        // дренировал — `console.error`/непойманные исключения внутри iframe
        // исчезали бесследно (BUG-1595: молчаливый отказ Turnstile-кадра).
        // `take_console_messages` — обычный drain Mutex<Vec>, engine-поток
        // не нужен. Собираем сначала: итерация держит `&self.frames`, а
        // push_batch/request_redraw требуют `&mut self`.
        let mut frame_msgs: Vec<(String, Vec<(u8, String)>)> = Vec::new();
        for frame in &self.frames {
            if let Some(js) = &frame.js {
                let msgs = js.take_console_messages();
                if !msgs.is_empty() {
                    frame_msgs.push((frame.url.clone(), msgs));
                }
            }
        }
        let had_frame_msgs = !frame_msgs.is_empty();
        for (url, msgs) in frame_msgs {
            if health_log::is_enabled() {
                for (level, text) in &msgs {
                    if *level == 2 {
                        health_log::log_console_error(&url, text);
                    }
                }
            }
            self.devtools_console.push_batch(msgs);
        }
        if had_frame_msgs && self.devtools_console.visible {
            self.relayout_chrome_host();
            self.request_redraw();
        }

        // PRISM-8: the cookie-banner shim reports every banner it closed; add
        // it to the persisted total and refresh the settings row when open.
        {
            let main_closed = self
                .drain_query_js(|j| j.take_cookie_banner_closed())
                .unwrap_or(0);
            let frame_closed: u64 = self
                .frames
                .iter()
                .filter_map(|f| f.js.as_ref())
                .map(|js| js.take_cookie_banner_closed())
                .sum();
            let closed = main_closed.saturating_add(frame_closed);
            if closed > 0 {
                self.cookie_banner_closed = self.cookie_banner_closed.saturating_add(closed);
                let total = i64::try_from(self.cookie_banner_closed).unwrap_or(i64::MAX);
                if let Err(e) = self.settings_store.set_cookie_banner_closed(total) {
                    eprintln!("cookie-banner: не удалось запомнить счётчик: {e}");
                }
                if self.settings_panel.visible {
                    self.relayout_chrome_host();
                    self.request_redraw();
                }
            }
        }

        // JS scroll requests: drain programmatic scrolls queued by scrollTo/scrollBy/
        // scrollIntoView.  Scroll position is applied directly to the existing layout
        // tree (no CSS re-computation needed — scroll only affects paint offsets), the
        // display list is rebuilt cheaply, and JS scroll-state cache is updated so
        // subsequent scrollTop/scrollLeft reads return the new values.
        // ADR-016 M2.2d: value-drain (`take_scroll_requests`) через `route_query_js`,
        // write-back (`update_scroll_states` + `fire_element_scroll`) через
        // `route_task_js` — снимаем прямые `self.js_ctx`-обращения. Под флагом
        // (`LUMEN_ENGINE_THREAD=1`) дренаж идёт блокирующим `query`, а последующая
        // write-back-`task` встаёт в очередь **после** него (read-after-write порядок
        // сохранён); без флага (по умолчанию) — прежние синхронные `js.<method>()`,
        // байт-идентично.
        self.drain_element_scroll_requests();

        // Page-level scroll requests from JS window.scrollTo / window.scrollBy.
        // Smooth requests go through the rAF-based animation; instant ones set
        // scroll_y directly (CSS Scroll Behavior L1 §3).
        // ADR-016 M2.2d: value-drain через `route_query_js`.
        //
        // SMOOTH-SCROLL: the horizontal half of `window.scrollTo(x, y)` /
        // `scrollIntoView` arrives on its own channel, instant only — a smooth
        // sequence is stepped from the shim, one request per frame.
        #[cfg(feature = "v8")]
        if let Some(target_x) = self.drain_query_js(|j| j.take_page_scroll_x_request()).flatten() {
            self.scroll_x_by(target_x - self.scroll_x);
        }
        #[cfg(feature = "v8")]
        for (target_y, snap) in self.drain_query_js(|j| j.take_page_scroll_requests()).unwrap_or_default()
        {
            // SMOOTH-SCROLL-2: `snap` rides the shim's FINAL animation step
            // (scrollIntoView's viewport scroll — the one JS scroll Blink
            // snaps). It must LAND here, not start a shell animation: the
            // shim pays its own `scrollend` a couple of frames after the last
            // step, and a glide still running past that point makes the
            // listener observe a position short of the target.
            if snap {
                let snapped = self.apply_page_y_snap(target_y);
                self.scroll_to(snapped);
            } else {
                self.scroll_to(target_y);
            }
        }

        // DOM GC idle tick: drain dead node IDs and purge JS-side per-node caches.
        // Runs every 30 s to free _lumen_listeners / _input_values entries for
        // nodes that were detached from the tree and have no live JS references.
        // ADR-016 M2.2d: dead-node computation остаётся на UI-потоке (нужны
        // `layout_source`-документ + `&mut gc_tick`), а сам `gc_collect` — чистый void —
        // уходит через `route_task_js`. Гейт `Some(_js)` сохранён, чтобы `gc_tick.poll`
        // тикал только при наличии JS-контекста, как прежде (байт-идентично флаг-офф).
        // ADR-016 M2.2c-2d (20): JS-presence gate reads `self.js_present` instead of
        // borrowing the `Arc` — kept in lockstep by `set_js_ctx`, so byte-identical.
        if self.js_present
            && let Some(ls) = self.layout_source.as_ref()
        {
            let dead = {
                let mut doc = ls.document.lock().unwrap();
                let dead = self.gc_tick.poll(&doc);
                if let Some(dead_nids) = dead.as_ref() {
                    // GAP-P3GCJSDOM срез 4: reclaim the dead subtrees' heap
                    // payload (and cascade-prune shadow_roots/template_contents)
                    // right here, before the JS-side purge below — see
                    // `Document::reclaim_dead_nodes`.
                    doc.reclaim_dead_nodes(dead_nids);
                }
                dead
            };
            if let Some(dead_nids) = dead {
                let ids: Vec<u32> = dead_nids
                    .iter()
                    .map(|n| n.index() as u32)
                    .collect();
                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                    j.gc_collect(&ids);
                });
            }
        }

        // Tab lifecycle: advance tier timers, trigger hibernation for overdue tabs.
        self.tick_lifecycle();

        // Focus mode (task #25): advance the Pomodoro countdown and keep
        // redrawing while the ring animates (only while active and running).
        if self.focus.active {
            self.focus.tick(now_ms);
            if self.focus.label_changed() {
                self.relayout_chrome_host();
            }
            if self.focus.timer.running {
                self.request_redraw();
            }
        }

        // Memory pressure: poll OS every 5 s; evict caches on Medium+ pressure.
        if let Some(level) = self.memory_poll.tick(&mut self.cache_registry) {
            self.image_cache.on_memory_pressure(level);
            self.display_list_cache.on_memory_pressure(level);
            if let Some(renderer) = &mut self.renderer {
                renderer.on_layer_memory_pressure(level);
                renderer.on_atlas_memory_pressure(level);
            }
        }

        // Пост-дренажный check: reload, запланированный через queue_task
        // (UserInteraction source), исполняется после microtask checkpoint.
        // `take` атомарно сбрасывает флаг, чтобы reload вызвался только раз.
        if self.pending_reload.take() {
            self.note_user_reload();
            self.reload();
        }

        // JS navigation: location.href=, assign(), replace(), reload().
        // Executed after the initial page render so the user sees something
        // before the redirect completes (matches browser behaviour).
        self.collect_js_nav_inbox();
        self.collect_js_url_inbox();
        self.collect_click_proceed();
        if let Some(nav) = self.pending_js_navigate.take() {
            match nav {
                JsNavigateRequest::Push(url) => {
                    click_log::log_js_nav("pushState/location.href", &url);
                    // GAP-NAVCTX срез 1 (BUG-884): HTML LS §7.4.5 — a
                    // `javascript:` URL never reaches the network/history
                    // machinery below; it always replaces in place (no new
                    // session-history entry), regardless of whether it was
                    // assigned via `location.href=` (push) or `.replace()`.
                    if let Some(code) = javascript_url_code(&url) {
                        // HTML LS §7.4.5 queues a task, but the shell only
                        // learns of the request after parsing — run it now so
                        // side effects land before `load` and a string
                        // completion still replaces the document
                        // (execution-timing/028).
                        if let Some(html) = self.eval_javascript_url(code) {
                            let current = self.current_display_url().to_owned();
                            self.navigate_replace(PageSource::Static { html, url: current });
                        }
                    } else if let Some((resolved, uir)) = self.js_navigate_to_gate(&url) {
                        // BUG-293: same file://-resolution + web→file guard as popups.
                        match resolve_js_navigation(&resolved, &self.source) {
                            Ok(source) => self.navigate_to(source.with_uir_header(uir).with_referrer(self.initiator_referrer(&resolved, None, ""))),
                            Err(reason) => eprintln!("Навигация заблокирована: {reason}"),
                        }
                    }
                }
                JsNavigateRequest::Replace(url) => {
                    click_log::log_js_nav("replaceState/location.replace", &url);
                    if let Some(code) = javascript_url_code(&url) {
                        if let Some(html) = self.eval_javascript_url(code) {
                            let current = self.current_display_url().to_owned();
                            self.navigate_replace(PageSource::Static { html, url: current });
                        }
                    } else if let Some((resolved, uir)) = self.js_navigate_to_gate(&url) {
                        match resolve_js_navigation(&resolved, &self.source) {
                            Ok(source) => self.navigate_replace(source.with_uir_header(uir).with_referrer(self.initiator_referrer(&resolved, None, ""))),
                            Err(reason) => eprintln!("Навигация заблокирована: {reason}"),
                        }
                    }
                }
                JsNavigateRequest::Reload => {
                    click_log::log_js_nav("location.reload", &self.source.describe());
                    self.reload();
                }
                // BUG-383: `form.submit()` / `form.requestSubmit()` from script.
                // The `submit` event (if any) already fired on the JS side, so
                // this runs the submission itself and nothing else.
                JsNavigateRequest::SubmitForm { form, submitter } => {
                    let form_id = NodeId::from_index(form as usize);
                    let submitter_id =
                        (submitter >= 0).then(|| NodeId::from_index(submitter as usize));
                    click_log::log_js_nav("form.submit", &self.source.describe());
                    self.run_form_submission(form_id, submitter_id, false);
                }
                // BUG-1818: scripted `<a target=…>`/`<area target=…>` activation.
                JsNavigateRequest::Link { url, target } => {
                    click_log::log_js_nav("link.target", &url);
                    if let Some(code) = javascript_url_code(&url) {
                        if let Some(html) = self.eval_javascript_url(code) {
                            let current = self.current_display_url().to_owned();
                            self.navigate_replace(PageSource::Static { html, url: current });
                        }
                    } else if let Some((resolved, uir)) = self.js_navigate_to_gate(&url) {
                        self.scripted_link_navigate(&resolved, &target, uir);
                    }
                }
            }
        }
    }

    /// `None` if the document's `navigate-to` policy blocks a JS-initiated
    /// navigation to `url` (`location.href=`/`.assign()`/`.replace()`) —
    /// GAP-CSPENF срез 34, `Some` returns the address to actually navigate to
    /// afterwards. Same shape as `click.rs::navigate_to_link_blocked` (срез
    /// 33): one document lock, gate, fire `securitypolicyviolation`.
    ///
    /// GAP-CSPENF срез 52: the returned address has
    /// `upgrade_navigation_url` already applied (UIR §4.1 step 5 ahead of the
    /// gate's step 6, same order as every other navigation gate in this
    /// crate) — the caller must navigate to it, not to the raw `url`, or the
    /// check above and the real navigation would disagree.
    ///
    /// `url` already comes out of the JS shim resolved
    /// (`_lumen_navigate_or_fragment`'s `new URL(raw, base).href`), so
    /// `resolve_href` below is normally a no-op pass-through for it — kept
    /// anyway so an unparseable `url` the shim passed through raw is handled
    /// the same way the click path handles one.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    /// GAP-CSPENF срез 54: returns `(resolved, send_uir_header)` — the
    /// second field is `true` when `policy` declares
    /// `upgrade-insecure-requests`, independent of whether `resolved` itself
    /// got rewritten, so the caller can pass it straight to
    /// `PageSource::with_uir_header`.
    fn js_navigate_to_gate(&mut self, url: &str) -> Option<(String, bool)> {
        let Some(ls) = self.layout_source.as_ref() else {
            return Some((url.to_owned(), false));
        };
        let csp_gate = {
            let doc = ls.document.lock().unwrap();
            let root = doc.root();
            crate::csp_enforce::document_csp_policy(&doc, root)
        };
        let Some((policy, original_policy)) = csp_gate else {
            return Some((url.to_owned(), false));
        };
        let uir = policy.iter().any(|p| p.upgrade_insecure_requests);
        let resolved = self.source.resolve_href(url);
        let resolved = crate::csp_enforce::upgrade_insecure_url(&policy, &resolved).unwrap_or(resolved);
        let self_origin = self.source.resource_base().and_then(|b| b.origin());
        if !crate::csp_enforce::navigate_to_blocked(&policy, &resolved, self_origin.as_ref()) {
            return Some((resolved, uir));
        }
        let blocked = resolved.clone();
        route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
            j.fire_csp_violation("navigate-to", &blocked, &original_policy);
        });
        eprintln!("location: navigation to {resolved} blocked by CSP navigate-to");
        None
    }

    /// BUG-1818: куда ведёт `target` скриптовой активации гиперссылки
    /// (`<a target=…>.click()` / `<area target=…>.click()`) — HTML LS §7.3.2
    /// «the rules for choosing a navigable», тем же порядком, что нативный
    /// клик в `click.rs` уже применяет к реальному нажатию. Шим маршрутизирует
    /// сюда только `_blank` и именованные target'ы; `_self`/`_top`/`_parent`/
    /// пустой он навигирует сам.
    ///
    /// `resolved` — адрес, уже прошедший `js_navigate_to_gate` (CSP + UIR).
    /// shortcut: opener/rel/referrerpolicy атрибуты ссылки сюда не доезжают —
    /// они нужны только ветке `_blank`, которую referrer-policy a-tag не
    /// использует; добавить при первом тесте со scripted `_blank`-кликом.
    fn scripted_link_navigate(&mut self, resolved: &str, target: &str, uir: bool) {
        let t = target.trim();
        let is_reserved = t.is_empty()
            || t.eq_ignore_ascii_case("_self")
            || t.eq_ignore_ascii_case("_top")
            || t.eq_ignore_ascii_case("_parent");
        if !is_reserved && !t.eq_ignore_ascii_case("_blank") {
            // Именованный target: сначала живой фрейм этого документа, затем
            // уже открытая вкладка с таким `window.name`, затем новая вкладка.
            if let Some(idx) = self.find_frame_by_name(t) {
                if links::is_navigable_href(resolved)
                    && let Some(nav_base) = self.frame_env.as_ref().map(|e| e.page_base.clone())
                {
                    self.navigate_frame_to(idx, resolved, &nav_base, None);
                }
                return;
            }
            if let Some(tab_idx) = self.find_tab_by_window_name(t) {
                lumen_js::window_messaging::arm_pending_window_name(t.to_owned());
                self.switch_tab(tab_idx);
            } else {
                self.open_new_tab();
                lumen_js::window_messaging::arm_pending_window_name(t.to_owned());
            }
        } else if t.eq_ignore_ascii_case("_blank") {
            self.open_new_tab();
        }
        // `_self`/`_top`/`_parent`/пустой — текущая страница (шим их не шлёт,
        // но прямой вызов значит именно её); `_blank`/именованная вкладка —
        // активная вкладка после `open_new_tab`/`switch_tab` выше.
        match resolve_js_navigation(resolved, &self.source) {
            Ok(source) => self.navigate_to(source.with_uir_header(uir)),
            Err(reason) => eprintln!("Навигация заблокирована: {reason}"),
        }
    }

    /// `navigate-to` гейт для `window.open(url)` — `None` если политика
    /// ЗАКРЫВАЮЩЕГО (opener) документа запрещает переход (GAP-CSPENF срез 35),
    /// иначе адрес, апгрейженный `upgrade-insecure-requests` (срез 53,
    /// продолжение среза 52 — тот же приём, что [`js_navigate_to_gate`]:
    /// UIR §4.1 шаг 5 обязан отработать раньше гейта шага 6, поэтому
    /// возвращается уже переписанный URL, а не исходный). Тот же контур, что
    /// [`js_navigate_to_gate`] (срез 34) и `click.rs::navigate_to_link_blocked`
    /// (срез 33): одна блокировка документа, гейт, `securitypolicyviolation`.
    ///
    /// Вызывается ДО `open_new_tab()`/`switch_tab()` в цикле обработки
    /// popup-запросов, пока `self.source`/`self.layout_source` ещё указывают
    /// на opener — навигация проверяется политикой инициатора, а не той
    /// вкладки, что ещё не существует.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    /// GAP-CSPENF срез 54: see [`Self::js_navigate_to_gate`] for the meaning
    /// of the returned `bool`.
    fn window_open_navigate_to_gate(&mut self, url: &str) -> Option<(String, bool)> {
        let Some(ls) = self.layout_source.as_ref() else {
            return Some((url.to_owned(), false));
        };
        let csp_gate = {
            let doc = ls.document.lock().unwrap();
            let root = doc.root();
            crate::csp_enforce::document_csp_policy(&doc, root)
        };
        let Some((policy, original_policy)) = csp_gate else {
            return Some((url.to_owned(), false));
        };
        let uir = policy.iter().any(|p| p.upgrade_insecure_requests);
        let resolved = self.source.resolve_href(url);
        let resolved = crate::csp_enforce::upgrade_insecure_url(&policy, &resolved).unwrap_or(resolved);
        let self_origin = self.source.resource_base().and_then(|b| b.origin());
        if !crate::csp_enforce::navigate_to_blocked(&policy, &resolved, self_origin.as_ref()) {
            return Some((resolved, uir));
        }
        let blocked = resolved.clone();
        route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
            j.fire_csp_violation("navigate-to", &blocked, &original_policy);
        });
        eprintln!("window.open: navigation to {resolved} blocked by CSP navigate-to");
        None
    }

    /// Дренаж element-скроллов, запрошенных из JS (`scrollTo`/`scrollBy`/
    /// `scrollIntoView`/`scrollLeft=`). Вызывается ДВАЖДЫ за `about_to_wait`:
    /// до rAF-помпы и на прежнем месте в конце тика. Скролл, заказанный
    /// скриптом, обязан попасть в `layout_box` до того, как rAF-колбэки того
    /// же кадра прочитают `scrollTop`/`scrollLeft` — иначе same-tick чтение
    /// видит layout без смещения (WPT focus/focus-centers-element).
    /// Второй вызов добирает запросы, поставленные самими rAF-колбэками.
    /// Тело — бывший inline-блок дренажа (ADR-016 M2.2d).
    #[cfg(feature = "v8")]
    fn drain_element_scroll_requests(&mut self) {
        let scroll_reqs = self.drain_query_js(|j| j.take_scroll_requests()).unwrap_or_default();
        // CSS Overflow L5 §3.1.8: «eventual scroll position» активных
        // smooth-анимаций — зеркало, не очередь; relations маркеров ниже и
        // `relayout()` читают его как смещения контейнеров.
        self.eventual_scroll_offsets = self
            .drain_query_js(|j| j.smooth_scroll_targets())
            .unwrap_or_default()
            .into_iter()
            .map(|(k, x, y)| (k, (x, y)))
            .collect();
        // Вьюпорт — до мутабельного заимствования `layout_box` ниже: им
        // позиционируются `background-attachment: fixed` слои (§3.6).
        let fixed_bg_vp = self.relayout_viewport();
        let mut cmd_ids: Vec<u32> = Vec::new();
        let mut marker_pf_dirty = false;
        if !scroll_reqs.is_empty()
            && let Some(lb) = self.layout_box.as_mut()
        {
            let mut changed = false;
            let mut scrolled_nids: Vec<u32> = Vec::new();
            for (nid, x, y) in scroll_reqs {
                if set_scroll_position(lb, NodeId::from_index(nid as usize), x, y) {
                    changed = true;
                    scrolled_nids.push(nid);
                }
            }
            // CSS Overflow L5 §2.1/§3.1.8: программный скролл — тоже «скролл
            // без цели»: current scroll target контейнера снимается, а фокус
            // на маркере следует за новой активной целью (тот же хвост, что
            // `apply_container_scroll` у колеса; `&mut self`-метод здесь
            // недоступен под заимствованием `lb`, поэтому поля напрямую).
            for &snid in &scrolled_nids {
                let node = NodeId::from_index(snid as usize);
                self.scroll_marker_targets.remove(&node.raw());
                if let Some((origin, kind, container)) = self.focused_pseudo
                    && kind == lumen_layout::PseudoKind::ScrollMarker as u8
                    && container == node
                {
                    // «eventual scroll position」 smooth-анимации (§3.1.8) —
                    // та же подмешка, что в `marker_scroll_offsets` (метод
                    // недоступен под мутабельным `lb`).
                    let mut moffs = lumen_layout::scroll_offsets(lb);
                    for (&raw, &(ex, ey)) in &self.eventual_scroll_offsets {
                        let e = moffs.entry(raw).or_insert([0.0, 0.0, 0.0, 0.0]);
                        e[0] = ex;
                        e[1] = ey;
                    }
                    let vp = fixed_bg_vp.map(|v| lumen_layout::MarkerViewport {
                        size: (v.width, v.height),
                        offset: (self.scroll_x, self.scroll_y),
                    });
                    let doc_guard = self
                        .layout_source
                        .as_ref()
                        .and_then(|s| s.document.lock().ok());
                    let active = doc_guard.as_deref().and_then(|doc| {
                        lumen_layout::scroll_marker_active_target(
                            lb,
                            doc,
                            container,
                            &self.scroll_marker_targets,
                            &moffs,
                            vp,
                        )
                    });
                    if let Some(active) = active
                        && active != origin
                    {
                        self.focused_pseudo = Some((active, kind, container));
                        marker_pf_dirty = true;
                    }
                }
            }
            if !scrolled_nids.is_empty() {
                // `&self`-метод здесь недоступен под заимствованием `lb` —
                // поля напрямую, как у `focused_pseudo` выше.
                let marker_targets = self.scroll_marker_targets.clone();
                crate::engine_bridge::route_task_js(
                    self.engine_thread.as_ref(),
                    self.js_ctx.as_ref(),
                    move |j| j.notify_scroll_marker_targets(marker_targets),
                );
            }
            if changed {
                // Rebuild display list with the updated scroll offsets.
                let mut new_dl = match fixed_bg_vp {
                    Some(vp) => crate::display_list_metrics::paint_ordered_in(lb, vp),
                    None => paint_ordered(lb),
                };
                // BUG-480 срез 14: paint_ordered пересобирает список из
                // layout и о фреймах не знает — без вклейки содержимое
                // фрейма исчезло бы на первом же скролле контейнера.
                crate::frames::splice_frame_content(&mut new_dl, &self.frames);
                let root_id = lb.node.index() as u32;
                self.tile_grid.update_from_diff(&self.display_list, &new_dl);
                // Cache directly — lb mutably borrows self.layout_box; only self.display_list_cache is touched here.
                let dl_hash = lumen_paint::hash_commands(&new_dl);
                self.display_list_cache.insert(root_id, new_dl.clone(), dl_hash, None);
                // Прямая запись полей: `layout_box` здесь заимствован
                // мутабельно, `&mut self` целиком взять нельзя.
                self.display_list = new_dl;
                self.display_list_epoch = next_dl_epoch(self.display_list_epoch);
                // Sync JS cache so scrollTop/scrollLeft reads are accurate, then fire
                // non-bubbling scroll events on each scrolled container.
                let states: HashMap<u32, [f32; 4]> = collect_scroll_containers_for_js_state(lb)
                    .iter()
                    // BUG-1573: `raw()`, не `index()` — ключ должен совпадать
                    // с `__nid__`/key-space `style_flush.rs` (raw).
                    .map(|c| (c.node.raw(), [c.scroll_x, c.scroll_y, c.scroll_width, c.scroll_height]))
                    .collect();
                let scrolled_nids_copy = scrolled_nids.clone();
                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                    j.update_scroll_states(states);
                    for nid in scrolled_nids {
                        j.fire_element_scroll(nid);
                        // BUG-822: a programmatic container scroll is
                        // applied in full right here — there is no
                        // per-container animation to wait for — so the
                        // sequence has already ended and `scrollend`
                        // follows `scroll` in the same frame.
                        j.fire_element_scrollend(nid);
                    }
                });
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
                cmd_ids = scrolled_nids_copy;
            }
        }
        if marker_pf_dirty {
            self.notify_pseudo_focus_change();
        }
        if !cmd_ids.is_empty() {
            self.restyle_scroll_state_queries();
            self.issue_container_scroll_command(&cmd_ids);
        }
    }
}

#[cfg(test)]
mod pump_inflight_tests {
    use super::PumpInflightGuard;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn clears_the_flag_on_drop_and_on_panic() {
        let flag = Arc::new(AtomicBool::new(true));
        drop(PumpInflightGuard(Arc::clone(&flag)));
        assert!(!flag.load(Ordering::Acquire));

        flag.store(true, Ordering::Release);
        let for_panic = Arc::clone(&flag);
        let caught = std::panic::catch_unwind(move || {
            let _guard = PumpInflightGuard(for_panic);
            panic!("pump batch panicked");
        });
        assert!(caught.is_err());
        assert!(!flag.load(Ordering::Acquire));
    }
}
