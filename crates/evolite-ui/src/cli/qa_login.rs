//! One startup unlock for an existing, isolated testnet copy. This is not a preset.
use super::Launch;
use evolite_api::{Network, Password};
#[cfg(qa_login)]
use std::io::IsTerminal;
use std::io::Read;
use std::path::Path;
use zeroize::Zeroizing;

const MODE: &str = "Use --qa-login --network testnet --data-dir <absolute test copy>.";
const INPUT: &str = "QA login requires one password on redirected standard input.";

#[cfg(qa_login)]
pub(super) fn checked(
    args: &[String],
    base: &Path,
    stdin: std::io::Stdin,
) -> Result<Launch, &'static str> {
    prepare(args, base, || {
        if stdin.is_terminal() {
            return Err(INPUT);
        }
        password(stdin)
    })
}

pub(crate) fn prepare(
    args: &[String],
    base: &Path,
    read: impl FnOnce() -> Result<Password, &'static str>,
) -> Result<Launch, &'static str> {
    // An allowlist also excludes duplicate flags, presets and future wallet modes.
    let mut rest = args.get(1..).ok_or(MODE)?;
    let mut login = false;
    let mut testnet = false;
    let mut dir = None;
    while let Some((flag, tail)) = rest.split_first() {
        rest = tail;
        match flag.as_str() {
            "--qa-login" if !login => login = true,
            "--network" if !testnet && tail.first().is_some_and(|s| s == "testnet") => {
                testnet = true;
                rest = &tail[1..];
            }
            "--data-dir" if dir.is_none() => {
                let (value, tail) = tail.split_first().ok_or(MODE)?;
                dir = Some(Path::new(value));
                rest = tail;
            }
            _ => return Err(MODE),
        }
    }
    let dir = dir.ok_or(MODE)?;
    if !login || !testnet || !isolated(dir, base).unwrap_or(false) {
        return Err(MODE);
    }
    let mut launch = Launch::from_args_with(args, |_| None);
    launch.qa_password = Some(read()?);
    Ok(launch)
}

// A canonical path alone cannot distinguish every alias (e.g. another drive mapping).
type FileId = (u64, u64);

#[cfg(windows)]
fn identity(path: &Path) -> std::io::Result<(FileId, u64)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
        GetFileInformationByHandle,
    };
    let file = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the live file owns the handle and info is writable for this call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    Ok((
        (u64::from(info.dwVolumeSerialNumber), index),
        u64::from(info.nNumberOfLinks),
    ))
}

#[cfg(unix)]
fn identity(path: &Path) -> std::io::Result<(FileId, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = path.metadata()?;
    Ok(((meta.dev(), meta.ino()), meta.nlink()))
}

fn linked(path: &Path) -> std::io::Result<bool> {
    let meta = path.symlink_metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Ok(true);
        }
    }
    Ok(meta.is_symlink() || (meta.is_file() && identity(path)?.1 != 1))
}

fn contains(root: &Path, child: &Path) -> std::io::Result<bool> {
    let id = identity(root)?.0;
    for ancestor in child.ancestors() {
        if identity(ancestor)?.0 == id {
            return Ok(true);
        }
    }
    Ok(false)
}

fn isolated(dir: &Path, base: &Path) -> std::io::Result<bool> {
    if !dir.is_absolute()
        || dir
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Ok(false);
    }
    for parent in dir.ancestors() {
        if linked(parent)? {
            return Ok(false);
        }
    }
    let absolute = dir.canonicalize()?;
    for name in ["evolite", "evolite-mainnet", "evolite-app"] {
        let default = base.join(name);
        if default.try_exists()? {
            let default = default.canonicalize()?;
            if contains(&default, &absolute)? || contains(&absolute, &default)? {
                return Ok(false);
            }
        }
    }
    if !dir.join("wallets").try_exists()? {
        return Ok(false);
    }
    // A copy must not redirect even individual wallet or settings files to the original.
    let mut pending = vec![dir.to_owned()];
    while let Some(folder) = pending.pop() {
        for entry in folder.read_dir()? {
            let entry = entry?;
            if linked(&entry.path())? {
                return Ok(false);
            }
            if entry.file_type()?.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    Ok(evolite_core::wallets_on(dir, Network::Testnet) > 0)
}

fn password(mut input: impl Read) -> Result<Password, &'static str> {
    // Read through EOF, with a fixed allocation even for malformed UTF-8 or excess input.
    let mut bytes = Zeroizing::new([0u8; 8192]);
    let mut used = 0;
    loop {
        let n = input.read(&mut bytes[used..]).map_err(|_| INPUT)?;
        if n == 0 {
            break;
        }
        used += n;
        if used == bytes.len() {
            return Err(INPUT);
        }
    }
    let text = std::str::from_utf8(&bytes[..used]).map_err(|_| INPUT)?;
    let text = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    if text.is_empty() || text.contains(['\r', '\n', '\0']) {
        return Err(INPUT);
    }
    Ok(Password::new(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qa_login_reads_exactly_one_utf8_password() {
        for input in [
            b"".as_slice(),
            b"\n",
            b"a\nb",
            b"a\0",
            b"\xff",
            &[b'x'; 8192],
        ] {
            assert!(password(input).is_err());
        }
        assert_eq!(password(b" a b \r\n".as_slice()).unwrap().expose(), " a b ");
    }
}
