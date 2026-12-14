//! Komponen cadangan untuk platform tanpa backend atau saat satu port gagal dibuat.

use super::*;

impl Adapters {
    /// Mulai dengan kemampuan kosong. Adaptor platform mengganti hanya komponen
    /// yang berhasil dibuat, sehingga kegagalan satu port tidak mematikan yang lain.
    pub fn unavailable(reason: &'static str) -> Self {
        let unavailable = Unavailable(reason);
        Self {
            sink: Box::<NullSink>::default(),
            source: Box::new(unavailable),
            monitors: Box::new(unavailable),
            clipboard: Box::new(unavailable),
            session: Box::new(unavailable),
            permissions: Box::new(unavailable),
            power: Box::new(unavailable),
            ble: None,
        }
    }
}

#[derive(Clone, Copy)]
struct Unavailable(&'static str);

impl Unavailable {
    fn unsupported(&self, what: &str) -> io::Error {
        io::Error::new(io::ErrorKind::Unsupported, format!("{what}: {}", self.0))
    }
}

#[derive(Default)]
struct NullSink {
    unsupported: u64,
}

impl InputSink for NullSink {
    fn caps(&self) -> SinkCaps {
        SinkCaps::default()
    }
    fn set_monitors(&mut self, _monitors: &[MonitorInfo]) {}
    fn dispatch(&mut self, _input: Input) -> io::Result<()> {
        self.unsupported += 1;
        Ok(())
    }
    fn unsupported_count(&self) -> u64 {
        self.unsupported
    }
    fn cleanup_pending(&self) -> bool {
        false
    }
    fn finish_cleanup(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl InputSource for Unavailable {
    fn caps(&self) -> SourceCaps {
        SourceCaps::default()
    }
    fn start(&mut self, _events: SyncSender<Captured>) -> io::Result<Box<dyn CaptureControl>> {
        Err(self.unsupported("capture"))
    }
}

impl MonitorProvider for Unavailable {
    fn monitors(&self) -> io::Result<Vec<MonitorInfo>> {
        Ok(Vec::new())
    }
    fn watch(&self, _changed: Sender<()>) {}
}

impl ClipboardBackend for Unavailable {
    fn caps(&self) -> ClipCaps {
        ClipCaps::default()
    }
    fn change_token(&self) -> u64 {
        0
    }
    fn peek(&self) -> io::Result<ClipMeta> {
        Err(self.unsupported("clipboard"))
    }
    fn read(&self) -> io::Result<ClipRead> {
        Err(self.unsupported("clipboard"))
    }
    fn write_text(&mut self, _text: &str, _expect: u64) -> Result<u64, ClipWriteError> {
        Err(ClipWriteError::Io(self.unsupported("clipboard")))
    }
    fn write_files(&mut self, _paths: &[PathBuf], _expect: u64) -> Result<u64, ClipWriteError> {
        Err(ClipWriteError::Io(self.unsupported("clipboard")))
    }
    fn clear_if_token(&mut self, _token: u64) -> io::Result<bool> {
        Err(self.unsupported("clipboard"))
    }
}

impl SessionWatch for Unavailable {
    fn watch(&self, _events: Sender<SessionEvent>) {}
}

impl OsPermissions for Unavailable {
    fn status(&self) -> PermStatus {
        PermStatus::uniform(PermState::NotApplicable)
    }
    fn request(&self, _which: PermKind) -> io::Result<()> {
        Err(self.unsupported("permissions"))
    }
}

impl PowerHint for Unavailable {
    fn hold_active(&self, _reason: &str) -> Box<dyn Send> {
        Box::new(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_include_the_platform_reason_without_advertising_capabilities() {
        let mut ports = Adapters::unavailable("offline");
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        for (error, component) in [
            (ports.source.start(tx).err().unwrap(), "capture"),
            (ports.clipboard.peek().unwrap_err(), "clipboard"),
            (
                ports.permissions.request(PermKind::PostEvents).unwrap_err(),
                "permissions",
            ),
        ] {
            assert_eq!(error.kind(), io::ErrorKind::Unsupported);
            assert_eq!(error.to_string(), format!("{component}: offline"));
        }
        assert_eq!(ports.sink.caps(), SinkCaps::default());
        assert_eq!(ports.source.caps(), SourceCaps::default());
        assert_eq!(ports.clipboard.caps(), ClipCaps::default());
        assert!(ports.ble.is_none());
    }
}
