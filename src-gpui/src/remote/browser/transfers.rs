use super::*;
use gpui_component::tooltip::Tooltip;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use yassh_gpui::{
    paths,
    sftp::{
        progress::{SftpProgress, ratio_progress},
        transfer::Direction,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransferStatus {
    Active,
    Done,
    Failed,
    Cancelled,
}

const SPEED_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Default)]
struct TransferActivity {
    remaining: AtomicUsize,
    changed: AtomicBool,
}

#[derive(Clone)]
pub(crate) struct TransferItem {
    pub id: String,
    pub label: String,
    state: Arc<Mutex<TransferState>>,
    activity: Arc<TransferActivity>,
}

#[derive(Clone, Copy)]
struct TransferState {
    status: TransferStatus,
    progress: u32,
    transferred: u64,
    total: Option<u64>,
    sample: Option<(Instant, u64)>,
    updated: Option<Instant>,
    speed: Option<f64>,
}

impl TransferItem {
    fn new(label: String, activity: Arc<TransferActivity>) -> Self {
        Self {
            id: paths::new_uuid(),
            label,
            activity,
            state: Arc::new(Mutex::new(TransferState {
                status: TransferStatus::Active,
                progress: 0,
                transferred: 0,
                total: None,
                sample: None,
                updated: None,
                speed: None,
            })),
        }
    }

    fn active(&self) -> bool {
        self.state.lock().unwrap().status == TransferStatus::Active
    }

    pub fn set_total(&self, total: u64) {
        self.state.lock().unwrap().total = Some(total);
        self.activity.changed.store(true, Ordering::Relaxed);
    }

    pub fn finish(&self, status: TransferStatus) {
        let mut state = self.state.lock().unwrap();
        if state.status == TransferStatus::Active && status != TransferStatus::Active {
            state.status = status;
            if status == TransferStatus::Done {
                state.progress = 100;
            }
            self.activity.remaining.fetch_sub(1, Ordering::Relaxed);
            self.activity.changed.store(true, Ordering::Relaxed);
        }
    }

    pub fn update(&self, progress: SftpProgress) {
        self.record_progress(progress.progress, progress.transferred, progress.total);
    }

    pub fn update_bytes(&self, transferred: u64, total: Option<u64>) {
        let progress = total.map_or(0, |total| ratio_progress(transferred, total, 0));
        self.record_progress(progress.min(99), Some(transferred), total);
    }

    #[cfg(windows)]
    pub(crate) fn add_bytes(&self, bytes: u64) {
        let mut state = self.state.lock().unwrap();
        let transferred = state.transferred.saturating_add(bytes);
        let progress = state
            .total
            .map_or(0, |total| ratio_progress(transferred, total, 0));
        self.record_state(&mut state, progress.min(99), Some(transferred), None);
    }

    fn record_progress(&self, progress: u32, transferred: Option<u64>, total: Option<u64>) {
        self.record_state(
            &mut self.state.lock().unwrap(),
            progress,
            transferred,
            total,
        );
    }

    fn record_state(
        &self,
        state: &mut TransferState,
        progress: u32,
        transferred: Option<u64>,
        total: Option<u64>,
    ) {
        if state.status != TransferStatus::Active {
            return;
        }
        self.activity.changed.store(true, Ordering::Relaxed);
        state.progress = progress.clamp(state.progress, 100);
        state.total = total.or(state.total);
        if let Some(bytes) = transferred {
            let now = Instant::now();
            state.transferred = bytes;
            state.updated = Some(now);
            let (time, previous) = *state.sample.get_or_insert((now, bytes));
            let elapsed = now.duration_since(time);
            if elapsed >= Duration::from_secs(1) {
                let speed = bytes.saturating_sub(previous) as f64 / elapsed.as_secs_f64();
                state.speed = Some(state.speed.map_or(speed, |old| old * 0.8 + speed * 0.2));
                state.sample = Some((now, bytes));
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct Transfer {
    id: String,
    direction: Direction,
    count: usize,
    activity: Arc<TransferActivity>,
    pub items: Arc<Vec<TransferItem>>,
    pub cancelled: Arc<AtomicBool>,
}

// Задача владеет своей группой независимо от порядка и очистки строк панели.
// При прерывании задачи или раннем выходе по ? завершаются только её строки.
pub(crate) struct TransferJob {
    transfer: Transfer,
    failed: bool,
}

impl std::ops::Deref for TransferJob {
    type Target = Transfer;

    fn deref(&self) -> &Transfer {
        &self.transfer
    }
}

impl TransferJob {
    pub(crate) fn finish(mut self, failed: bool) {
        self.failed = failed;
    }
}

impl Drop for TransferJob {
    fn drop(&mut self) {
        self.transfer.finish(self.failed);
    }
}

impl Transfer {
    pub fn new(direction: Direction, labels: impl IntoIterator<Item = String>) -> Self {
        let activity = Arc::new(TransferActivity::default());
        let items: Vec<_> = labels
            .into_iter()
            .map(|label| TransferItem::new(label, activity.clone()))
            .collect();
        activity.remaining.store(items.len(), Ordering::Relaxed);
        Self {
            id: paths::new_uuid(),
            direction,
            count: items.len(),
            activity,
            items: Arc::new(items),
            cancelled: Arc::default(),
        }
    }

    pub(crate) fn start(self, panel: &mut Vec<Self>) -> TransferJob {
        panel.push(self.clone());
        TransferJob {
            transfer: self,
            failed: true,
        }
    }

    pub fn finish(&self, failed: bool) {
        if !self.active() {
            return;
        }
        let status = if self.cancelled.load(Ordering::Relaxed) {
            TransferStatus::Cancelled
        } else if failed {
            TransferStatus::Failed
        } else {
            TransferStatus::Done
        };
        for item in self.items.iter() {
            item.finish(status);
        }
    }

    fn active(&self) -> bool {
        self.activity.remaining.load(Ordering::Relaxed) != 0
    }

    fn has_finished_items(&self) -> bool {
        self.activity.remaining.load(Ordering::Relaxed) < self.items.len()
    }

    fn succeeded(&self) -> bool {
        !self.items.is_empty()
            && !self.cancelled.load(Ordering::Relaxed)
            && self
                .items
                .iter()
                .all(|item| item.state.lock().unwrap().status == TransferStatus::Done)
    }
}

impl Client {
    pub(crate) fn transfers_mut(&mut self, tab: usize) -> Option<&mut Vec<Transfer>> {
        if let Some(s3) = self.s3_tabs.get_mut(&tab) {
            return Some(&mut s3.transfers);
        }
        self.remotes
            .get_mut(&tab)
            .map(|remote| &mut remote.browser.transfers)
    }

    pub(crate) fn watch_transfer(&self, tab: usize, transfer: &Transfer, cx: &mut Context<Self>) {
        let transfer = transfer.clone();
        cx.spawn(async move |owner, cx| {
            let mut last_change = None;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let active = owner
                    .update(cx, |this, cx| {
                        if !this.s3_tabs.contains_key(&tab) && !this.remotes.contains_key(&tab) {
                            return false;
                        }
                        let active =
                            transfer.active() && !transfer.cancelled.load(Ordering::Relaxed);
                        // При остановке потока один раз сбрасываем скорость на экране.
                        let changed = transfer.activity.changed.swap(false, Ordering::Relaxed);
                        let stale =
                            last_change.is_some_and(|time: Instant| time.elapsed() > SPEED_TIMEOUT);
                        if changed {
                            last_change = Some(Instant::now());
                        } else if stale {
                            last_change = None;
                        }
                        if this.page == Page::Remote(tab) && (changed || stale || !active) {
                            cx.notify();
                        }
                        if !active && transfer.succeeded() && this.config.sftp_sound_enabled {
                            let volume = this.config.sftp_sound_volume;
                            this.runtime.spawn_blocking(move || {
                                crate::transfer_sound::play_success(volume)
                            });
                        }
                        active
                    })
                    .unwrap_or(false);
                if !active {
                    break;
                }
            }
        })
        .detach();
    }
    pub(crate) fn transfer_panel(
        &self,
        tab: usize,
        transfers: &[Transfer],
        cx: &Context<Client>,
    ) -> Div {
        let c = self;
        let p = c.ui.palette();
        let active = transfers.iter().filter(|task| task.active()).count();
        let finished = transfers.iter().any(Transfer::has_finished_items);
        column()
            .w(px(350.))
            .max_w(relative(0.35))
            .flex_none()
            .min_h_0()
            .border_l_1()
            .border_color(rgba(p.border))
            .child(
                row()
                    .h(TOOLBAR_HEIGHT)
                    .px(px(15.))
                    .gap(px(8.))
                    .flex_none()
                    .border_b_1()
                    .border_color(rgba(p.border))
                    .child(icon("cloud-upload", 16.).text_color(rgb(p.accent)))
                    .child(
                        div()
                            .truncate()
                            .flex_1()
                            .font_weight(FontWeight::BOLD)
                            .child(format!("{} ({active})", c.t("sftp.tasks"))),
                    )
                    .when(finished, |d| {
                        d.child(
                            c.button("clear-sftp-tasks", c.t("sftp.clear"), false)
                                .h(px(26.))
                                .px(px(10.))
                                .text_size(px(c.font() - 3.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(transfers) = this.transfers_mut(tab) {
                                        transfers.retain_mut(|group| {
                                            if group.has_finished_items() {
                                                Arc::make_mut(&mut group.items)
                                                    .retain(TransferItem::active);
                                            }
                                            !group.items.is_empty()
                                        });
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
            )
            .when(transfers.is_empty(), |d| {
                d.child(
                    center()
                        .flex_1()
                        .px(px(20.))
                        .text_center()
                        .whitespace_normal()
                        .text_color(rgb(p.muted))
                        .child(c.t("sftp.transferEmpty")),
                )
            })
            .when(!transfers.is_empty(), |d| {
                d.child(
                    column()
                        .id(("sftp-tasks", tab))
                        .flex_1()
                        .min_h_0()
                        .py(px(15.))
                        .pl(px(8.))
                        .pr(px(15.))
                        .gap(px(10.))
                        .overflow_y_scrollbar()
                        .children(
                            transfers
                                .iter()
                                .map(|group| self.transfer_group(tab, group, cx)),
                        ),
                )
            })
    }

    fn transfer_group(&self, tab: usize, group: &Transfer, cx: &Context<Client>) -> Div {
        let c = self;
        if group.count == 1 {
            return self.transfer_item(tab, group, &group.items[0], cx);
        }
        let title = c
            .t(match group.direction {
                Direction::Upload => "sftp.uploadGroup",
                Direction::Download => "sftp.downloadGroup",
            })
            .replace("{count}", &group.items.len().to_string());
        let p = c.ui.palette();
        c.surface()
            .bg(rgb(p.background))
            .rounded(px(9.))
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(7.))
            .p(px(10.))
            .child(
                row()
                    .gap(px(8.))
                    .justify_between()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(c.font() - 1.))
                            .child(title),
                    )
                    .child(self.transfer_action(tab, group, None, cx)),
            )
            .children(
                group
                    .items
                    .iter()
                    .map(|item| self.transfer_item(tab, group, item, cx)),
            )
    }

    fn transfer_item(
        &self,
        tab: usize,
        group: &Transfer,
        item: &TransferItem,
        cx: &Context<Client>,
    ) -> Div {
        let c = self;
        let p = c.ui.palette();
        let state = *item.state.lock().unwrap();
        let active = state.status == TransferStatus::Active;
        let (mark, color, status) = match state.status {
            TransferStatus::Active => {
                let speed = if state
                    .updated
                    .is_some_and(|time| time.elapsed() > SPEED_TIMEOUT)
                {
                    Some(0.)
                } else {
                    state.speed
                };
                let remaining = state
                    .total
                    .map(|total| total.saturating_sub(state.transferred));
                let seconds = match (remaining, speed) {
                    (Some(0), _) => Some(0),
                    (Some(bytes), Some(speed)) if speed > 0. => {
                        Some((bytes as f64 / speed).ceil() as u64)
                    }
                    _ => None,
                };
                let status = c
                    .t("sftp.transferSpeedRemaining")
                    .replace(
                        "{speed}",
                        &format!("{:.0}", speed.unwrap_or(0.) * 8. / 1_000_000.),
                    )
                    .replace(
                        "{minutes}",
                        &seconds.map_or("--".into(), |seconds| (seconds / 60).to_string()),
                    )
                    .replace(
                        "{seconds}",
                        &seconds.map_or("--".into(), |seconds| format!("{:02}", seconds % 60)),
                    );
                (format!("{}%", state.progress), p.accent, status)
            }
            TransferStatus::Done => ("OK".into(), 0x1fb466, c.t("common.success")),
            TransferStatus::Failed => ("!".into(), 0xff5555, c.t("common.error")),
            TransferStatus::Cancelled => ("–".into(), p.muted, c.t("sftp.transferCancelled")),
        };
        let badge_color = if state.status == TransferStatus::Done {
            p.accent
        } else {
            color
        };
        c.surface()
            .bg(rgb(p.background))
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(3.))
            .rounded(px(6.))
            .p(px(10.))
            .child(
                row()
                    .gap(px(8.))
                    .min_h(px(18.))
                    .child(icon(
                        if group.direction == Direction::Upload {
                            "upload"
                        } else {
                            "download"
                        },
                        14.,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(c.font() - 1.))
                            .child(item.label.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(badge_color))
                            .text_size(px(c.font() - 3.))
                            .font_weight(FontWeight::BOLD)
                            .child(mark),
                    )
                    .when(!active || group.count == 1, |d| {
                        d.child(self.transfer_action(tab, group, Some(item), cx))
                    }),
            )
            .child(
                div()
                    .id((
                        ElementId::from(SharedString::from(item.id.clone())),
                        "sftp-progress",
                    ))
                    .h(px(4.))
                    .w_full()
                    .rounded_full()
                    .overflow_hidden()
                    .bg(rgba(p.border))
                    .child(TransferProgress {
                        target: state.progress as f32 / 100.,
                        color,
                    }),
            )
            .child(
                row()
                    .justify_between()
                    .gap(px(5.))
                    .text_size(px(c.font() - 3.))
                    .text_color(rgb(p.muted))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        div()
                            .flex_none()
                            .child(state.total.map_or("--".into(), size_label)),
                    )
                    .child(div().min_w_0().truncate().child(status)),
            )
    }

    fn transfer_action(
        &self,
        tab: usize,
        group: &Transfer,
        item: Option<&TransferItem>,
        cx: &Context<Client>,
    ) -> Stateful<Div> {
        let c = self;
        let group_id = group.id.clone();
        let item_id = item.map(|item| item.id.clone());
        let cancel = item.map_or_else(|| group.active(), TransferItem::active);
        let title = c.t("common.cancel");
        let p = c.ui.palette();
        let foreground = rgb(p.text);
        let tooltip_bg = Hsla::from(rgb(p.background)).blend(rgba(0x00000040).into());
        let disabled = cancel && group.cancelled.load(Ordering::Relaxed);
        c.icon_button(
            SharedString::from(item_id.clone().unwrap_or_else(|| group_id.clone())),
            "x",
            14.,
        )
        .size(px(18.))
        .flex_none()
        .text_color(rgb(p.muted))
        .when(cancel, |d| {
            d.tooltip(move |w, cx| {
                Tooltip::new(title.clone())
                    .bg(tooltip_bg)
                    .text_color(foreground)
                    .rounded(px(6.))
                    .build(w, cx)
            })
        })
        .when(disabled, |d| d.cursor_default().opacity(0.35))
        .when(!disabled, |d| {
            d.hover(move |d| d.bg(rgb(p.hover)).text_color(rgb(p.text)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(transfers) = this.transfers_mut(tab) else {
                        return;
                    };
                    if let Some(index) = transfers.iter().position(|group| group.id == group_id) {
                        if cancel {
                            transfers[index].cancelled.store(true, Ordering::Relaxed);
                        }
                        if let Some(item_id) = &item_id {
                            Arc::make_mut(&mut transfers[index].items)
                                .retain(|item| &item.id != item_id);
                        }
                        if item_id.is_none() || transfers[index].items.is_empty() {
                            transfers.remove(index);
                        }
                        cx.notify();
                    }
                }))
        })
    }
}

#[derive(IntoElement)]
struct TransferProgress {
    target: f32,
    color: u32,
}

impl RenderOnce for TransferProgress {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let fraction = gpui_base::transition(
            "sftp-transfer-width",
            self.target,
            gpui_base::Transition::new(Duration::from_millis(160)).ease(|t| t),
            window,
            cx,
        );
        div()
            .h_full()
            .w(relative(fraction))
            .rounded_full()
            .bg(rgb(self.color))
    }
}

#[cfg(test)]
mod tests {
    use super::{Direction, Transfer, TransferItem, TransferStatus};
    use std::sync::{Arc, atomic::Ordering};

    #[test]
    fn завершение_передачи_не_меняет_соседнюю_группу() {
        let mut panel = Vec::new();
        let first = Transfer::new(Direction::Download, ["a".into()]).start(&mut panel);
        let second = Transfer::new(Direction::Upload, ["b".into()]).start(&mut panel);
        first.finish(false);
        assert!(panel[0].succeeded());
        assert!(panel[1].active());
        drop(second);
        assert!(!panel[1].active());
        assert!(!panel[1].succeeded());
    }

    #[test]
    fn очистка_панели_сохраняет_индексы_работающей_задачи() {
        let mut panel = Vec::new();
        let job = Transfer::new(Direction::Upload, ["a".into(), "b".into()]).start(&mut panel);
        job.items[0].finish(TransferStatus::Done);
        job.items[0].finish(TransferStatus::Failed);
        assert!(panel[0].has_finished_items());
        Arc::make_mut(&mut panel[0].items).retain(TransferItem::active);
        assert!(!panel[0].has_finished_items());
        assert_eq!(job.items[1].id, panel[0].items[0].id);
        job.cancelled.store(true, Ordering::Relaxed);
        job.finish(false);
        assert!(!panel[0].active());
        assert!(panel[0].items[0].state.lock().unwrap().status == TransferStatus::Cancelled);
    }
}
