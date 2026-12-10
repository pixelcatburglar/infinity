//! Deployment-owned immutable package payloads, authenticated against DAO identities.
//! No client protocol is mirrored. Files contain original registration, source and
//! frozen retained data; neither database payload fallback nor garbage collection exists.
//! First publication streams buffered JSON, explicitly flushes it, then syncs before installation.
use std::{fs::{self, File, OpenOptions}, io::{BufWriter, Read, Write}, path::{Path, PathBuf}, sync::atomic::{AtomicU64, Ordering}};
use anyhow::Context;
use infinity_config::lua::LuaConfig;
use infinity_storage::dao::lua_content::PackageRow;

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PackageData {
    #[serde(flatten)]
    pub identity: PackageRow,
    pub registration: Vec<u8>,
    pub source: Vec<u8>,
    pub data: Vec<u8>,
}
impl std::ops::Deref for PackageData {
    type Target = PackageRow;
    fn deref(&self) -> &Self::Target { &self.identity }
}

pub(crate) fn path(config: &LuaConfig, identity: &PackageRow) -> PathBuf {
    let mut name = infinity_core::hash::hex_bytes(&identity.fingerprint);
    name.push_str(".json");
    Path::new(&config.content_pack_dir).join(name)
}

pub(crate) fn load(config: &LuaConfig, identity: &PackageRow) -> anyhow::Result<PackageData> {
    let label = format!("retained content pack {}/{}", identity.namespace, identity.version);
    (|| {
        // JSON byte arrays require at most four characters per byte. Retained
        // envelopes already have the shared bounded expansion allowance.
        let maximum = config.data_file_limit_bytes.checked_mul(super::RETAINED_SIZE_FACTOR + 2)
            .and_then(|n| n.checked_mul(4)).and_then(|n| n.checked_add(config.data_file_limit_bytes))
            .context("invalid content pack size limit")?;
        let mut bytes = Vec::new();
        File::open(path(config, identity))?.take(maximum as u64 + 1).read_to_end(&mut bytes)?;
        anyhow::ensure!(bytes.len() <= maximum, "content pack exceeds size limit");
        let package: PackageData = serde_json::from_slice(&bytes)?;
        anyhow::ensure!(&package.identity == identity, "content pack identity mismatch");
        super::verify_row(&package, config.data_file_limit_bytes)?;
        Ok(package)
    })().with_context(|| label)
}

#[cfg(windows)]
fn install_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        #[link_name = "MoveFileExW"]
        fn move_file_ex_w(source: *const u16, destination: *const u16, flags: u32) -> i32;
    }
    /// Win32 MoveFileExW: return only after the move reaches disk; never replace.
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: both paths are owned, NUL-terminated UTF-16 buffers, alive for the call.
    if unsafe { move_file_ex_w(source.as_ptr(), destination.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn install_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::hard_link(source, destination)
}

fn sync_directory(root: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let absolute = std::path::absolute(root)?;
        for directory in absolute.ancestors() {
            File::open(directory)?.sync_all()?;
        }
    }
    #[cfg(not(unix))]
    let _ = root; // Windows install_file supplies the write-through name publication.
    Ok(())
}

fn sync_file(path: &Path) -> std::io::Result<()> {
    // FlushFileBuffers on Windows requires write access to the existing file.
    OpenOptions::new().read(true).write(true).open(path)?.sync_all()
}

/// Fully durable immutable files precede the database publication transaction.
/// A failed transaction may leave an unreferenced file, never a dangling identity.
pub(in crate::lua) fn persist(config: &LuaConfig, package: &PackageData) -> anyhow::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    super::verify_row(package, config.data_file_limit_bytes)?;
    fs::create_dir_all(&config.content_pack_dir)?;
    let destination = path(config, &package.identity);
    sync_directory(Path::new(&config.content_pack_dir))?;
    if destination.exists() {
        anyhow::ensure!(load(config, &package.identity)? == *package, "content pack identity collision for {}/{}", package.namespace, package.version);
        sync_file(&destination)?;
        return Ok(());
    }
    let temporary = destination.with_extension(format!("{}.{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let result = (|| -> anyhow::Result<()> {
        let mut file = BufWriter::new(OpenOptions::new().write(true).create_new(true).open(&temporary)?);
        serde_json::to_writer(&mut file, package)?;
        file.flush()?;
        file.get_ref().sync_all()?;
        drop(file);
        match install_file(&temporary, &destination) {
            Ok(()) => {},
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                anyhow::ensure!(load(config, &package.identity)? == *package, "content pack identity collision for {}/{}", package.namespace, package.version);
                sync_file(&destination)?;
            },
            Err(error) => return Err(error.into()),
        }
        if temporary.try_exists()? { fs::remove_file(&temporary)?; }
        sync_directory(Path::new(&config.content_pack_dir))?;
        Ok(())
    })();
    if result.is_err() { let _ = fs::remove_file(&temporary); }
    result.with_context(|| format!("persist content pack {}/{}", package.namespace, package.version))
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
