//! Cancel remote file processes when the owning foreground task is dropped.
use gpui_kit::BackgroundExecutor;
use hive_core::command::Cancellation;
use std::sync::Arc;

struct CancelOnDrop(Arc<Cancellation>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub(crate) async fn run<T: Send + 'static>(
    executor: BackgroundExecutor,
    work: impl FnOnce(&Cancellation) -> T + Send + 'static,
) -> T {
    run_with(executor, Arc::default(), work).await
}

pub(crate) async fn run_with<T: Send + 'static>(
    executor: BackgroundExecutor,
    cancellation: Arc<Cancellation>,
    work: impl FnOnce(&Cancellation) -> T + Send + 'static,
) -> T {
    let guard = CancelOnDrop(cancellation.clone());
    let result = executor.spawn(async move { work(&cancellation) }).await;
    drop(guard);
    result
}
