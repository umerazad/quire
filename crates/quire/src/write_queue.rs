//! Writes a view starts and stays usable during. A view that kept only its latest write in an
//! `Option<Task>` cancelled the one still running when the next began, or when the view closed,
//! since dropping a GPUI task stops it.

use futures::channel::oneshot;
use gpui::{App, Context, Task};

/// Runs a view's writes one after another, each to its end.
#[derive(Default)]
pub struct WriteQueue {
    last: Option<oneshot::Receiver<()>>,
    waiting: usize,
}

impl WriteQueue {
    pub fn is_busy(&self) -> bool {
        self.waiting > 0
    }

    /// Starts `write` once every earlier write of `view` has ended, so it reads what they wrote,
    /// then tells the view how it went. The write goes on when the view closes.
    pub fn run<V: 'static, T: 'static>(
        view: &mut V,
        queue: fn(&mut V) -> &mut WriteQueue,
        write: impl FnOnce(&mut App) -> Task<T> + 'static,
        done: impl FnOnce(&mut V, T, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) {
        let (ended, last) = oneshot::channel();
        let writes = queue(view);
        let before = writes.last.replace(last);
        writes.waiting += 1;
        cx.spawn(async move |view, cx| {
            if let Some(before) = before {
                before.await.ok();
            }
            let result = cx.update(write).await;
            view.update(cx, |view, cx| {
                queue(view).waiting -= 1;
                done(view, result, cx);
                cx.notify();
            })
            .ok();
            ended.send(()).ok();
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, TestAppContext};
    use std::{cell::RefCell, rc::Rc, time::Duration};

    #[derive(Default)]
    struct View {
        writes: WriteQueue,
        done: Vec<usize>,
    }

    #[gpui::test]
    fn writes_run_in_turn_and_outlive_their_view(cx: &mut TestAppContext) {
        let log = Rc::new(RefCell::new(Vec::new()));
        let view = cx.new(|_| View::default());
        for number in 0..3 {
            let log = log.clone();
            let write = move |cx: &mut App| {
                log.borrow_mut().push(format!("start {number}"));
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    log.borrow_mut().push(format!("end {number}"));
                    number
                })
            };
            view.update(cx, |view, cx| {
                let done = |view: &mut View, number, _: &mut Context<View>| view.done.push(number);
                WriteQueue::run(view, |view| &mut view.writes, write, done, cx)
            });
        }
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.done, [0]);
            assert!(view.writes.is_busy());
        });
        drop(view);
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        let expected = ["start 0", "end 0", "start 1", "end 1", "start 2", "end 2"];
        assert_eq!(*log.borrow(), expected);
    }
}
