//! The async runtime the daemon runs on, in the `coocoo` binary and in the desktop app.

/// A runtime whose threads get a CPU at once, also when agents keep all of them busy: the daemon
/// needs little time, but without it no chat opens.
///
/// macOS orders waiting threads by their quality of service, which a process may raise for its own
/// threads without rights. On Linux the daemon's cgroup does this ([`coocoo_proto::cgroup`]).
pub fn builder() -> tokio::runtime::Builder {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder.thread_name("coocoo").enable_all();
    #[cfg(target_os = "macos")]
    builder.on_thread_start(|| {
        // SAFETY: changes only the calling thread, a plain pthread without scheduling attributes.
        let err = unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INITIATED, 0) };
        if err != 0 {
            tracing::warn!("cannot raise a thread of the daemon: {}", std::io::Error::from_raw_os_error(err));
        }
    });
    builder
}
