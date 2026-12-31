//! WIC 可能 Clone 流来并行读取帧、ICC 和 EXIF。副本共享同一只读文件，
//! 但各有独立逻辑位置。不能用 File::try_clone 的共享系统游标表示流位置。
use std::{
    ffi::c_void,
    fs::File,
    io::{Read, Seek, SeekFrom},
    sync::{Arc, Mutex},
};
use windows::{
    Win32::{Foundation::*, System::Com::*},
    core::{HRESULT, Ref, Result, implement},
};

#[implement(IStream)]
struct FileStream {
    file: Arc<Mutex<File>>,
    position: Mutex<u64>,
    len: u64,
}

pub(super) fn read_only(file: File) -> std::io::Result<IStream> {
    let len = file.metadata()?.len();
    Ok(FileStream {
        file: Arc::new(Mutex::new(file)),
        position: Mutex::new(0),
        len,
    }
    .into())
}

impl ISequentialStream_Impl for FileStream_Impl {
    fn Read(&self, ptr: *mut c_void, count: u32, read: *mut u32) -> HRESULT {
        // COM 允许不传已读计数。调用方的缓冲可能尚未初始化，不直接把它当成
        // Rust &mut [u8]；分段拷贝也让单次巨大请求不需要同等大小的临时分配。
        if !read.is_null() {
            unsafe { read.write(0) }
        }
        if count == 0 {
            return S_OK;
        }
        if ptr.is_null() {
            return STG_E_INVALIDPOINTER;
        }
        let Ok(mut pos) = self.position.lock() else {
            return STG_E_READFAULT;
        };
        if *pos >= self.len {
            return S_FALSE;
        }
        let Ok(mut file) = self.file.lock() else {
            return STG_E_READFAULT;
        };
        if let Err(e) = file.seek(SeekFrom::Start(*pos)) {
            return io_code(e);
        }
        let mut buf = [0u8; 32 << 10];
        let mut done = 0;
        let size = u64::from(count).min(self.len - *pos) as usize;
        while done < size {
            let n = (size - done).min(buf.len());
            match file.read(&mut buf[..n]) {
                Ok(0) => break,
                Ok(n) => {
                    // ISequentialStream::Read 保证目标可写 count 字节，n 已受剩余量约束。
                    unsafe {
                        std::ptr::copy_nonoverlapping(buf.as_ptr(), ptr.cast::<u8>().add(done), n)
                    }
                    *pos += n as u64;
                    done += n;
                    if !read.is_null() {
                        unsafe { read.write(done as u32) }
                    }
                }
                Err(e) => return io_code(e),
            }
        }
        if done == count as usize {
            S_OK
        } else {
            S_FALSE
        }
    }
    fn Write(&self, _: *const c_void, _: u32, written: *mut u32) -> HRESULT {
        if !written.is_null() {
            unsafe { written.write(0) }
        }
        STG_E_ACCESSDENIED
    }
}

fn io_code(e: std::io::Error) -> HRESULT {
    e.raw_os_error()
        .map(|n| HRESULT::from_win32(n as u32))
        .unwrap_or(STG_E_READFAULT)
}

impl IStream_Impl for FileStream_Impl {
    fn Seek(&self, offset: i64, origin: STREAM_SEEK, new: *mut u64) -> Result<()> {
        let mut pos = self.position.lock().map_err(|_| STG_E_SEEKERROR)?;
        let base = match origin {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => *pos,
            STREAM_SEEK_END => self.len,
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        *pos = base.checked_add_signed(offset).ok_or(STG_E_SEEKERROR)?;
        if !new.is_null() {
            unsafe { new.write(*pos) }
        }
        Ok(())
    }
    fn Stat(&self, out: *mut STATSTG, _: &STATFLAG) -> Result<()> {
        if out.is_null() {
            return Err(STG_E_INVALIDPOINTER.into());
        }
        // 不把实际文件名交给编解码器，也不允许按名称重新打开。
        unsafe {
            out.write(STATSTG {
                r#type: STGTY_STREAM.0 as u32,
                cbSize: self.len,
                ..Default::default()
            })
        }
        Ok(())
    }
    fn Clone(&self) -> Result<IStream> {
        let position = *self.position.lock().map_err(|_| STG_E_SEEKERROR)?;
        Ok(FileStream {
            file: self.file.clone(),
            position: Mutex::new(position),
            len: self.len,
        }
        .into())
    }
    fn SetSize(&self, _: u64) -> Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }
    fn CopyTo(&self, _: Ref<IStream>, _: u64, _: *mut u64, _: *mut u64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Commit(&self, _: &STGC) -> Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }
    fn Revert(&self) -> Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }
    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }
    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }
}

#[test]
fn cloned_streams_seek_independently_and_never_write() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("流.dat");
    std::fs::write(&path, b"abcd")?;
    let mut file = File::open(path)?;
    file.seek(SeekFrom::End(0))?;
    let stream = read_only(file)?;
    let mut buf = [0u8; 3];
    unsafe {
        let mut size = STATSTG::default();
        stream.Stat(&mut size, STATFLAG_NONAME)?;
        assert_eq!(size.cbSize, 4);
        stream.Seek(1, STREAM_SEEK_CUR, None)?;
        let copy = stream.Clone()?;
        stream.Seek(-1, STREAM_SEEK_END, None)?;
        let mut n = 0;
        assert_eq!(
            stream.Read(buf.as_mut_ptr().cast(), 3, Some(&mut n)),
            S_FALSE
        );
        assert_eq!((n, buf[0]), (1, b'd'));
        assert_eq!(copy.Read(buf.as_mut_ptr().cast(), 3, None), S_OK);
        assert_eq!(&buf, b"bcd");
        assert!(copy.Seek(-5, STREAM_SEEK_CUR, None).is_err());
        assert_eq!(copy.Write(buf.as_ptr().cast(), 3, None), STG_E_ACCESSDENIED);
    }
    Ok(())
}
