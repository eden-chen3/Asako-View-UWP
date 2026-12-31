//! Redacted crash diagnostics shared by the UWP shell.
//!
//! Only fixed panic categories and redacted native exception records are
//! written. Raw panic messages, document text, file names, full module paths
//! and other user data must never reach crash.log.

use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
    sync::Once,
    time::{SystemTime, UNIX_EPOCH},
};

fn panic_summary(message: &str) -> &'static str {
    if message.contains("char boundary") {
        "invalid UTF-8 boundary"
    } else if message.contains("out of bounds") || message.contains("slice index") {
        "index out of bounds"
    } else if message.contains("overflow") {
        "arithmetic overflow"
    } else if message.contains("unwrap()") {
        "unwrap failed"
    } else if message.contains("borrowed") {
        "borrow conflict"
    } else if message.contains("assertion") {
        "assertion failed"
    } else {
        "panic (details redacted)"
    }
}

fn write_crash_line(path: &Path, location: &str, message: &str) {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let summary = panic_summary(message);
    if let Ok(mut log) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(
            log,
            "{} UTC-ms {:?} {}: {}",
            time.as_millis(),
            std::thread::current().id(),
            location,
            summary
        );
    }
}

/// Rust panic hooks do not see unhandled native exceptions raised by PDFium,
/// DirectWrite or graphics drivers. Register the upstream 1.12.0 top-level
/// filter once, log only the exception code plus module basename/RVA, and pass
/// the exception to the previous filter without trying to continue execution.
#[cfg(windows)]
mod native_crash {
    use std::{
        fs::{File, OpenOptions},
        io::Write,
        os::windows::io::AsRawHandle,
        path::Path,
        sync::{
            OnceLock,
            atomic::{AtomicBool, Ordering},
        },
    };
    use windows_sys::Win32::{
        Foundation::FILETIME,
        Storage::FileSystem::WriteFile,
        System::{
            Diagnostics::Debug::*,
            Memory::{MEM_IMAGE, MEMORY_BASIC_INFORMATION, VirtualQuery},
            ProcessStatus::K32GetModuleBaseNameW,
            SystemInformation::GetSystemTimeAsFileTime,
            Threading::{GetCurrentProcess, SetThreadStackGuarantee},
        },
    };

    static FILE: OnceLock<File> = OnceLock::new();
    static PREVIOUS: OnceLock<LPTOP_LEVEL_EXCEPTION_FILTER> = OnceLock::new();
    static BUSY: AtomicBool = AtomicBool::new(false);

    pub(super) fn install(path: &Path) {
        // Open the append handle while healthy. The exception path must not
        // touch the path, allocate heap memory or acquire a log lock.
        let Ok(file) = OpenOptions::new().create(true).append(true).open(path) else {
            return;
        };
        if FILE.set(file).is_err() {
            return;
        }
        // SAFETY: the filter and file live until process exit. Leave room for
        // UI-thread stack-overflow handling.
        unsafe {
            let mut reserve = 64 * 1024;
            SetThreadStackGuarantee(&mut reserve);
            let _ = PREVIOUS.set(SetUnhandledExceptionFilter(Some(filter)));
        }
    }

    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        if BUSY.swap(true, Ordering::Relaxed) {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        // SAFETY: the system supplies a valid exception record for the
        // duration of the callback; never dereference the faulting address.
        unsafe {
            if let Some(record) = info.as_ref().and_then(|p| p.ExceptionRecord.as_ref())
                && let Some(file) = FILE.get()
            {
                append(file, record);
            }
            let result = if let Some(Some(previous)) = PREVIOUS.get() {
                previous(info)
            } else {
                EXCEPTION_CONTINUE_SEARCH
            };
            BUSY.store(false, Ordering::Relaxed);
            result
        }
    }

    fn append(file: &File, record: &EXCEPTION_RECORD) {
        let mut time = FILETIME::default();
        let mut memory = MEMORY_BASIC_INFORMATION::default();
        let mut name = [0u16; 260];
        let mut offset = 0usize;
        let address = record.ExceptionAddress;
        // SAFETY: VirtualQuery queries only image mappings; read a basename
        // rather than a full path. Unrecognized addresses never log pointers.
        let len = unsafe {
            GetSystemTimeAsFileTime(&mut time);
            if VirtualQuery(address, &mut memory, size_of::<MEMORY_BASIC_INFORMATION>()) != 0
                && memory.Type == MEM_IMAGE
            {
                offset = (address as usize).saturating_sub(memory.AllocationBase as usize);
                K32GetModuleBaseNameW(
                    GetCurrentProcess(),
                    memory.AllocationBase,
                    name.as_mut_ptr(),
                    name.len() as u32,
                ) as usize
            } else {
                0
            }
        };
        let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        let ms = (ticks / 10000).saturating_sub(11644473600000);
        // Fill one fixed buffer so the handler cannot allocate. Module names
        // reject control characters, colons and separators so they cannot
        // forge another log line or leak a path.
        let mut line = [0u8; 1024];
        let mut out = &mut line[..];
        let _ = write!(
            out,
            "{ms} UTC-ms SEH 0x{:08X} module=",
            record.ExceptionCode as u32
        );
        if let Some(base) = name.get(..len).filter(|s| {
            !s.is_empty()
                && len < name.len()
                && !s.iter().any(|&c| c < 32 || matches!(c, 47 | 58 | 92))
        }) {
            for c in char::decode_utf16(base.iter().copied()) {
                let _ = write!(out, "{}", c.unwrap_or(char::REPLACEMENT_CHARACTER));
            }
        } else {
            let _ = out.write_all(b"unknown");
        }
        let _ = writeln!(out, " RVA=0x{offset:X}");
        let remaining = out.len();
        let mut written = 0;
        // SAFETY: synchronous append; buffer and written length stay valid.
        unsafe {
            WriteFile(
                file.as_raw_handle(),
                line.as_ptr(),
                (line.len() - remaining) as u32,
                &mut written,
                std::ptr::null_mut(),
            );
        }
    }

    #[test]
    #[ignore = "进程级钩子；在独立测试进程中验证注册、回调和移交，不触发真实崩溃"]
    fn registered_native_filter() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("crash.log");
        // Invoke the registered callback with a synthetic record in this
        // isolated test process; never raise a real system exception.
        let old = unsafe { SetUnhandledExceptionFilter(None) };
        install(&path);
        let registered = unsafe { SetUnhandledExceptionFilter(old) }.unwrap();
        let mut record = EXCEPTION_RECORD {
            ExceptionAddress: VirtualQuery as *const () as *mut _,
            ExceptionCode: 0xc0000005_u32 as i32,
            ..Default::default()
        };
        let info = EXCEPTION_POINTERS {
            ExceptionRecord: &mut record,
            ContextRecord: std::ptr::null_mut(),
        };
        assert_eq!(unsafe { registered(&info) }, EXCEPTION_CONTINUE_SEARCH);
        let log = std::fs::read_to_string(path)?.to_ascii_lowercase();
        assert!(log.contains(" utc-ms seh 0xc0000005 module="));
        assert!(log.contains("rva=0x"));
        assert!(!log.contains(['/', '\\', ':']));
        Ok(())
    }

    #[test]
    fn native_record_is_append_only_and_path_free() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("crash.log");
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let record = EXCEPTION_RECORD {
            ExceptionAddress: filter as *const () as *mut _,
            ExceptionCode: 0xc0000005_u32 as i32,
            ..Default::default()
        };
        append(&file, &record);
        append(
            &file,
            &EXCEPTION_RECORD {
                ExceptionCode: 0xc00000fd_u32 as i32,
                ..Default::default()
            },
        );
        let log = std::fs::read_to_string(&path)?;
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("SEH 0xC0000005 module="));
        assert!(lines[0].contains(" RVA=0x"));
        assert!(lines[1].contains("SEH 0xC00000FD module=unknown RVA=0x0"));
        assert!(!log.contains(['/', '\\', ':']));
        Ok(())
    }
}

static INSTALL: Once = Once::new();

pub(crate) fn install_crash_log(path: PathBuf) {
    INSTALL.call_once(|| {
        #[cfg(windows)]
        native_crash::install(&path);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let location = info
                .location()
                .map(|location| location.to_string())
                .unwrap_or_default();
            write_crash_line(&path, &location, info.payload_as_str().unwrap_or_default());
            previous(info);
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_summary_redacts_document_data() {
        assert_eq!(
            panic_summary("byte index 1 is not a char boundary; it is inside '书' of `我的书`"),
            "invalid UTF-8 boundary"
        );
        assert_eq!(
            panic_summary("我的书：私人批注"),
            "panic (details redacted)"
        );
    }

    #[test]
    fn crash_log_lines_use_fixed_summary_and_append() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("crash.log");
        write_crash_line(&path, "crates/example.rs:10:2", "我的书：私人批注");
        write_crash_line(
            &path,
            "crates/example.rs:20:4",
            "byte index 1 is not a char boundary; it is inside '书' of `我的书`",
        );

        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("UTC-ms"));
        assert!(lines[0].contains("crates/example.rs:10:2"));
        assert!(lines[0].contains("panic (details redacted)"));
        assert!(lines[1].contains("crates/example.rs:20:4"));
        assert!(lines[1].contains("invalid UTF-8 boundary"));
        assert!(!text.contains("我的书"));
    }
}
