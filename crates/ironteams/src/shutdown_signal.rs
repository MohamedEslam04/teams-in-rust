//! SIGTERM and SIGINT end the app through the same path as a quit.
//!
//! `kill <pid>`, a session logout or a package manager stopping the app send SIGTERM; Ctrl+C in
//! a terminal sends SIGINT. Without a handler the process dies on the spot: no window state, no
//! `Cmd::Quit` to the engine (a live call is not ended, presence is not cleared), and no `clean
//! exit` line in the log. [`install`] makes the first signal quit the Slint event loop, so `main`
//! runs its whole shutdown and ends with `logging::log_exit()`. A second signal while that
//! shutdown still runs leaves at once: the way out for a shutdown that hangs.

/// Starts listening on `rt`. `on_signal` is called for the first SIGTERM or SIGINT (it asks the
/// event loop to quit); a later one ends the process with the status a signal death would have.
/// Does nothing on Windows (a GUI process has no console signals there).
#[cfg(unix)]
pub fn install(
    rt: &tokio::runtime::Handle,
    on_signal: impl Fn(&'static str) + Send + 'static,
) -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    // Registered here, not in the task: a signal sent right after `install` returns is not lost.
    let _in_runtime = rt.enter();
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    rt.spawn(async move {
        let first = tokio::select! {
            _ = term.recv() => "SIGTERM",
            _ = int.recv() => "SIGINT",
        };
        tracing::info!(signal = first, "signal: quitting");
        on_signal(first);
        let second = tokio::select! {
            _ = term.recv() => 128 + libc::SIGTERM,
            _ = int.recv() => 128 + libc::SIGINT,
        };
        tracing::warn!("signal: again while quitting; leaving now");
        std::process::exit(second);
    });
    Ok(())
}

#[cfg(not(unix))]
pub fn install(
    _rt: &tokio::runtime::Handle,
    _on_signal: impl Fn(&'static str) + Send + 'static,
) -> std::io::Result<()> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A SIGTERM reaches the callback instead of ending the test process.
    #[test]
    fn sigterm_calls_the_callback() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (tx, rx) = mpsc::channel();
        install(rt.handle(), move |name| {
            let _ = tx.send(name);
        })
        .unwrap();
        // SAFETY: raising a signal this process handles.
        unsafe { libc::raise(libc::SIGTERM) };
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok("SIGTERM"));
    }
}
