//! Windows' Recycle Bin. What goes there can be brought back in the Explorer, to where it was.
//! Nothing is ever deleted for good here: what the bin does not take stays.

use std::path::{Path, PathBuf};

#[cfg(windows)]
pub use shell::put;

#[cfg(not(windows))]
pub fn put(_: &Path) -> Result<PathBuf, String> {
    Err("There is no Recycle Bin here, so it was not deleted".into())
}

#[cfg(windows)]
mod shell {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use windows::core::{implement, Ref, Result as Done, HRESULT, HSTRING, PCWSTR};
    use windows::Win32::Foundation::E_ABORT;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
    use windows::Win32::UI::Shell::{
        FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem, SHCreateItemFromParsingName, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NO_CONNECTED_ELEMENTS, FOF_NO_UI,
        SIGDN_FILESYSPATH, TSF_DELETE_RECYCLE_IF_POSSIBLE,
    };

    use super::*;

    /// What Windows says while it works.
    #[derive(Clone, Default)]
    struct Told {
        /// It would have been deleted for good.
        refused: Rc<Cell<bool>>,
        /// Where it lies in the bin.
        place: Rc<RefCell<Option<PathBuf>>>,
    }

    #[implement(IFileOperationProgressSink)]
    struct Watch(Told);

    impl IFileOperationProgressSink_Impl for Watch_Impl {
        /// Asked before anything happens. Without this sign Windows would delete it for good, as
        /// it does with what is too large for the bin, and without asking, as it may show no window.
        fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> Done<()> {
            if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 != 0 {
                return Ok(());
            }
            self.0.refused.set(true);
            Err(E_ABORT.into())
        }

        fn PostDeleteItem(&self, _: u32, _: Ref<IShellItem>, done: HRESULT, new: Ref<IShellItem>) -> Done<()> {
            if let (true, Some(new)) = (done.is_ok(), new.as_ref()) {
                // SAFETY: the name is Windows' own, ends with a zero, and is given back once.
                unsafe {
                    let name = new.GetDisplayName(SIGDN_FILESYSPATH)?;
                    *self.0.place.borrow_mut() = name.to_string().ok().map(PathBuf::from);
                    CoTaskMemFree(Some(name.0.cast()));
                }
            }
            Ok(())
        }

        fn StartOperations(&self) -> Done<()> { Ok(()) }
        fn FinishOperations(&self, _: HRESULT) -> Done<()> { Ok(()) }
        fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Done<()> { Ok(()) }
        fn PostRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Done<()> { Ok(()) }
        fn PreMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Done<()> { Ok(()) }
        fn PostMoveItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Done<()> { Ok(()) }
        fn PreCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR) -> Done<()> { Ok(()) }
        fn PostCopyItem(&self, _: u32, _: Ref<IShellItem>, _: Ref<IShellItem>, _: &PCWSTR, _: HRESULT, _: Ref<IShellItem>) -> Done<()> { Ok(()) }
        fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Done<()> { Ok(()) }
        fn PostNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Ref<IShellItem>) -> Done<()> { Ok(()) }
        fn UpdateProgress(&self, _: u32, _: u32) -> Done<()> { Ok(()) }
        fn ResetTimer(&self) -> Done<()> { Ok(()) }
        fn PauseTimer(&self) -> Done<()> { Ok(()) }
        fn ResumeTimer(&self) -> Done<()> { Ok(()) }
    }

    fn work(dir: &Path, told: &Told) -> Done<()> {
        let watch: IFileOperationProgressSink = Watch(told.clone()).into();
        // SAFETY: this thread has COM, and all that is given lives until the work is done.
        unsafe {
            let all: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            all.SetOperationFlags(FOF_ALLOWUNDO | FOF_NO_UI | FOF_NO_CONNECTED_ELEMENTS | FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE)?;
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(dir), None)?;
            all.DeleteItem(&item, &watch)?;
            all.PerformOperations()
        }
    }

    /// Puts a folder into the Recycle Bin as a whole. Returns where it lies there.
    pub fn put(dir: &Path) -> Result<PathBuf, String> {
        // The shell takes only whole paths.
        let dir = std::path::absolute(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        // The shell wants a thread of its own kind.
        let run = || {
            // SAFETY: ended below on the same thread, after all that came from it is let go.
            let begun = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
            let told = Told::default();
            let done = begun.ok().and_then(|()| work(&dir, &told));
            if begun.is_ok() {
                // SAFETY: as above.
                unsafe { CoUninitialize() };
            }
            (done.map_err(|e| e.to_string()), told.refused.get(), told.place.take())
        };
        let (done, refused, place) = std::thread::scope(|s| s.spawn(run).join()).map_err(|_| "The Recycle Bin did not answer")?;
        match (place, dir.exists()) {
            (Some(place), false) => Ok(place),
            _ if refused => Err("Windows cannot put it into the Recycle Bin: it is too large for it, or this disk has none. So it was not deleted".into()),
            (_, true) => Err(format!("Windows did not put it into the Recycle Bin, so it was not deleted{}", done.err().map(|e| format!(": {e}")).unwrap_or_default())),
            (None, false) => Err("It is gone, but Windows did not say that it is in the Recycle Bin. Look there".into()),
        }
    }
}

/// Takes what a test put there out again, and only that.
#[cfg(all(test, windows))]
pub fn forget(place: &Path) {
    let name = place.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with("$R") && place.components().any(|c| c.as_os_str().eq_ignore_ascii_case("$Recycle.Bin")), "{}", place.display());
    std::fs::remove_dir_all(place).unwrap();
    std::fs::remove_file(place.with_file_name(name.replacen("$R", "$I", 1))).unwrap();
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn what_goes_into_the_bin_can_be_brought_back() {
        let dir = std::env::temp_dir().join(format!("einstar-bin-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a scan/inner")).unwrap();
        std::fs::write(dir.join("a scan/inner/frames.bin"), "all of it").unwrap();
        let place = put(&dir.join("a scan")).unwrap();
        assert!(!dir.join("a scan").exists() && std::fs::read(place.join("inner/frames.bin")).unwrap() == b"all of it");
        // The note beside it says where it goes when it is brought back.
        let note = std::fs::read(place.with_file_name(place.file_name().unwrap().to_str().unwrap().replacen("$R", "$I", 1))).unwrap();
        // In full, as the folder for temporary files may be given in its short form, such as RUNNER~1.
        let home = dir.canonicalize().unwrap().join("a scan");
        let home: Vec<u8> = home.to_str().unwrap().trim_start_matches(r"\\?\").encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(note.windows(home.len()).any(|w| w == home), "{}", String::from_utf8_lossy(&note));
        forget(&place);
        assert!(put(&dir.join("nothing")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
