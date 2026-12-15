//! Release tooling for the pipeline: make a signing key, write a signed
//! channel manifest for a set of built artifacts, and check one. Built
//! with the `appimage` feature, it also packs the Linux AppImage.

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use ed25519_dalek::SigningKey;
use pace_update::{Artifact, Channel, Envelope, Manifest, TrustedKey};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::PathBuf};

/// Environment variable holding the signing key, as 64 hex digits, or
/// `test` for the public test key ([`pace_update::test_signing_key`]).
/// The key is never taken from the command line, where other users could
/// see it.
const KEY_ENV: &str = "PACE_RELEASE_KEY";

#[derive(Parser)]
#[command(version = pace_update::VERSION, about = "Sign and check release manifests")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a signing key. Writes the secret to a file only its owner can
    /// read and prints the public key to compile into the apps.
    Keygen {
        /// Where to write the secret key.
        #[arg(long)]
        out: PathBuf,
    },
    /// Write a signed manifest for built artifacts.
    Manifest {
        #[arg(long)]
        channel: Channel,
        #[arg(long)]
        version: String,
        #[arg(long)]
        commit: String,
        /// Where the artifacts will be downloadable from; each file's name
        /// is appended.
        #[arg(long)]
        base_url: String,
        #[arg(long)]
        out: PathBuf,
        /// How many days it counts from now. By default 30 for nightly and
        /// 180 for stable: sign it again before then (`pace-release renew`),
        /// or computers stop trusting what it says.
        #[arg(long, value_name = "DAYS")]
        valid_days: Option<u64>,
        /// One per platform, as `platform=path`, such as
        /// `linux-x86_64=dist/pace-linux-x86_64.tar.zst`.
        #[arg(required = true)]
        artifacts: Vec<String>,
    },
    /// Signs an existing manifest again with new dates, offering exactly
    /// what it offered: for a channel with nothing new to release before
    /// its manifest expires.
    Renew {
        /// The manifest to sign again. It must verify against the key.
        #[arg(long = "in")]
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// As for `manifest`.
        #[arg(long, value_name = "DAYS")]
        valid_days: Option<u64>,
    },
    /// Check a manifest and print what it offers. Without --key, it must
    /// be signed by a key built into the apps.
    Verify {
        /// A signer's public key, in hex, to trust instead.
        #[arg(long)]
        key: Option<String>,
        /// Whether that key may sign stable releases.
        #[arg(long)]
        stable: bool,
        manifest: PathBuf,
    },
    /// Pack a folder into an AppImage: the runtime, then the folder as a
    /// SquashFS image. What `scripts/package.sh appimage` runs.
    #[cfg(feature = "appimage")]
    Appimage {
        /// The AppImage runtime (AppImage/type2-runtime's `runtime-x86_64`).
        #[arg(long)]
        runtime: PathBuf,
        /// The folder to pack, with `AppRun` at its top.
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Keygen { out } => {
            let key = pace_update::generate_key()?;
            write_secret(&out, &hex::encode(key.to_bytes()))?;
            println!(
                "public key: {}",
                hex::encode(key.verifying_key().to_bytes())
            );
            println!("secret key written to {}", out.display());
        }
        Command::Manifest {
            channel,
            version,
            commit,
            base_url,
            out,
            valid_days,
            artifacts,
        } => {
            semver::Version::parse(&version).context("the version is not a semantic version")?;
            if !pace_update::allowed_url(&format!("{base_url}/")) {
                bail!("the base URL must be https");
            }
            let key = signing_key()?;
            let mut entries = BTreeMap::new();
            for spec in artifacts {
                let (platform, path) = spec
                    .split_once('=')
                    .with_context(|| format!("expected platform=path, got {spec:?}"))?;
                let path = PathBuf::from(path);
                let bytes =
                    fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
                if !pace_update::is_test_key(&key) && built_with_test_keys(&bytes)? {
                    bail!(
                        "REFUSED: {} was built with the test-keys feature: its programs \
                         trust a key whose secret is public. It must never be published. \
                         Build the release without `--features pace-update/test-keys`",
                        path.display()
                    );
                }
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .context("an artifact needs a file name")?;
                entries.insert(
                    platform.to_owned(),
                    Artifact {
                        url: format!("{}/{name}", base_url.trim_end_matches('/')),
                        size: bytes.len() as u64,
                        sha256: hex::encode(Sha256::digest(&bytes)),
                    },
                );
            }
            let published = pace_update::state::now();
            let days = valid_days.unwrap_or_else(|| pace_update::default_validity_days(channel));
            let manifest = Manifest {
                channel,
                version,
                commit,
                protocol: pace_protocol::VERSION,
                min_protocol: pace_protocol::VERSION,
                published,
                expires: published + days * 86_400,
                artifacts: entries,
            };
            let envelope = Envelope::sign(&manifest, &key);
            fs::write(&out, envelope.to_json())
                .with_context(|| format!("cannot write {}", out.display()))?;
            println!("wrote {}", out.display());
        }
        Command::Renew {
            input,
            out,
            valid_days,
        } => {
            let key = signing_key()?;
            let json = fs::read_to_string(&input)
                .with_context(|| format!("cannot read {}", input.display()))?;
            let mut manifest = Envelope::from_json(&json)?.verify(&[TrustedKey {
                key: key.verifying_key().to_bytes(),
                stable: true,
            }])?;
            let days =
                valid_days.unwrap_or_else(|| pace_update::default_validity_days(manifest.channel));
            manifest.published = pace_update::state::now();
            manifest.expires = manifest.published + days * 86_400;
            fs::write(&out, Envelope::sign(&manifest, &key).to_json())
                .with_context(|| format!("cannot write {}", out.display()))?;
            println!("wrote {}, valid for {days} days", out.display());
        }
        Command::Verify {
            key,
            stable,
            manifest,
        } => {
            let json = fs::read_to_string(&manifest)
                .with_context(|| format!("cannot read {}", manifest.display()))?;
            let envelope = Envelope::from_json(&json)?;
            let verified = match key {
                Some(key) => {
                    let mut bytes = [0u8; 32];
                    hex::decode_to_slice(key.trim(), &mut bytes)
                        .context("the key is not 64 hex digits")?;
                    envelope.verify(&[TrustedKey { key: bytes, stable }])?
                }
                None => envelope.verify(pace_update::TRUSTED_KEYS)?,
            };
            println!("{}", serde_json::to_string_pretty(&verified)?);
        }
        #[cfg(feature = "appimage")]
        Command::Appimage { runtime, dir, out } => appimage::pack(&runtime, &dir, &out)?,
    }
    Ok(())
}

/// Whether a release archive (`.tar.zst`, or anything else read as it
/// is) holds a program built with the test-keys feature: its version
/// line carries a marker no release build contains.
fn built_with_test_keys(archive: &[u8]) -> anyhow::Result<bool> {
    use std::io::Read;
    let marker = pace_update::test_keys_marker().into_bytes();
    // An AppImage's programs are inside its compressed file system.
    if pace_update::install::is_appimage(archive) {
        #[cfg(feature = "appimage")]
        return appimage::holds(archive, &marker);
        #[cfg(not(feature = "appimage"))]
        bail!(
            "cannot look inside an AppImage for a test-keys build: build pace-release with \
             `--features appimage`"
        );
    }
    // The Mac app's disk image: zlib-compressed blocks of a file system.
    if pace_update::bundle::is_disk_image(archive) {
        #[cfg(feature = "appimage")]
        return disk_image::holds(archive, &marker);
        #[cfg(not(feature = "appimage"))]
        bail!(
            "cannot look inside a disk image for a test-keys build: build pace-release with \
             `--features appimage`"
        );
    }
    let mut unpacked = Vec::new();
    let unpacked_ok = ruzstd::decoding::StreamingDecoder::new(archive)
        .is_ok_and(|mut zstd| zstd.read_to_end(&mut unpacked).is_ok());
    let bytes = if unpacked_ok { &unpacked[..] } else { archive };
    Ok(bytes.windows(marker.len()).any(|w| w == marker))
}

/// Reading the Mac app's disk image (UDIF), for the marker of a
/// test-keys build: the trailer names a property list whose `blkx`
/// tables say where each compressed block of the file system is. Only the
/// kinds `hdiutil create -format UDZO` writes are read (zlib, raw, zeros);
/// any other is refused rather than passed unread.
#[cfg(feature = "appimage")]
mod disk_image {
    use anyhow::{Context, bail};
    use base64::Engine;

    fn u32_at(b: &[u8], at: usize) -> anyhow::Result<u32> {
        Ok(u32::from_be_bytes(
            b.get(at..at + 4)
                .context("the disk image is cut short")?
                .try_into()?,
        ))
    }

    fn u64_at(b: &[u8], at: usize) -> anyhow::Result<u64> {
        Ok(u64::from_be_bytes(
            b.get(at..at + 8)
                .context("the disk image is cut short")?
                .try_into()?,
        ))
    }

    pub fn holds(image: &[u8], marker: &[u8]) -> anyhow::Result<bool> {
        let koly = &image[image.len() - 512..];
        let fork = u64_at(koly, 0x18)? as usize;
        let (xml_at, xml_len) = (u64_at(koly, 0xD8)? as usize, u64_at(koly, 0xE0)? as usize);
        let xml = image
            .get(xml_at..xml_at + xml_len)
            .context("the disk image's table is outside it")?;
        let xml = std::str::from_utf8(xml).context("the disk image's table is not text")?;
        let mut tail: Vec<u8> = Vec::new();
        let mut tables = 0;
        for data in xml.split("<data>").skip(1) {
            let text: String = data
                .split("</data>")
                .next()
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let Ok(table) = base64::engine::general_purpose::STANDARD.decode(text) else {
                continue;
            };
            if !table.starts_with(b"mish") {
                continue;
            }
            tables += 1;
            let start = fork + u64_at(&table, 24)? as usize;
            for n in 0..u32_at(&table, 0xC8)? as usize {
                let entry = 0xCC + n * 40;
                let kind = u32_at(&table, entry)?;
                let (at, len) = (
                    start + u64_at(&table, entry + 24)? as usize,
                    u64_at(&table, entry + 32)? as usize,
                );
                let block = || {
                    image
                        .get(at..at + len)
                        .context("a block is outside the disk image")
                };
                let bytes = match kind {
                    // Zeros, a comment, the end, or space left unused.
                    0x0000_0000 | 0x0000_0002 | 0x7fff_fffe | 0xffff_ffff => continue,
                    0x0000_0001 => block()?.to_vec(),
                    0x8000_0005 => {
                        miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(block()?, 64 << 20)
                            .map_err(|e| anyhow::anyhow!("a block does not inflate: {e:?}"))?
                    }
                    other => bail!(
                        "a block of the disk image is stored as kind {other:#x}, which this \
                         check does not read: make the image with `hdiutil create -format UDZO`"
                    ),
                };
                // A marker cut in two by a block boundary is still found.
                tail.extend_from_slice(&bytes);
                if tail.windows(marker.len()).any(|w| w == marker) {
                    return Ok(true);
                }
                let keep = tail.len().min(marker.len());
                tail.drain(..tail.len() - keep);
            }
        }
        if tables == 0 {
            bail!("the disk image has no block tables to read");
        }
        Ok(false)
    }
}

/// Packing an AppImage, and reading one back.
///
/// An AppImage is the runtime (a small static program that mounts what
/// follows it, or unpacks it where there is no FUSE) and a SquashFS image
/// of the folder, one after the other in a single file. The image is
/// written here, with the `backhand` crate, so that the build needs no
/// tool besides the runtime itself.
#[cfg(feature = "appimage")]
mod appimage {
    use anyhow::{Context, bail};
    use backhand::{
        FilesystemCompressor, FilesystemReader, FilesystemWriter, InnerNode, NodeHeader,
        compression::{CompressionOptions, Compressor, Zstd},
    };
    use std::{
        fs,
        io::{BufWriter, Cursor, Read, Seek, SeekFrom, Write},
        os::unix::fs::PermissionsExt,
        path::Path,
    };

    /// Squashfs blocks of 1 MiB at zstd's level 19: the programs are read
    /// a block at a time, so larger blocks would make them slower to
    /// start for little gain in size.
    const BLOCK: u32 = 1 << 20;
    const LEVEL: u32 = 19;

    pub fn pack(runtime: &Path, dir: &Path, out: &Path) -> anyhow::Result<()> {
        let head =
            fs::read(runtime).with_context(|| format!("cannot read {}", runtime.display()))?;
        if !pace_update::install::is_appimage(&head) {
            bail!("{} is not an AppImage runtime", runtime.display());
        }
        if !dir.join("AppRun").is_file() {
            bail!(
                "{} has no AppRun, so it is not an AppImage's folder",
                dir.display()
            );
        }
        let mut image = FilesystemWriter::default();
        image.set_block_size(BLOCK);
        image.set_compressor(FilesystemCompressor::new(
            Compressor::Zstd,
            Some(CompressionOptions::Zstd(Zstd {
                compression_level: LEVEL,
            })),
        )?);
        // The same bytes from the same folder: no clock, no builder's
        // user. Everything belongs to root and is dated by the release.
        let time = std::env::var("SOURCE_DATE_EPOCH")
            .ok()
            .and_then(|t| t.parse().ok())
            .unwrap_or(0);
        image.set_time(time);
        image.set_root_mode(0o755);
        let mut entries = vec![];
        walk(dir, dir, &mut entries)?;
        entries.sort();
        for relative in &entries {
            let path = dir.join(relative);
            let meta = fs::symlink_metadata(&path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            let header = NodeHeader::new((meta.permissions().mode() & 0o7777) as u16, 0, 0, time);
            if meta.is_dir() {
                image.push_dir(relative, NodeHeader::new(0o755, 0, 0, time))?;
            } else if meta.is_symlink() {
                image.push_symlink(fs::read_link(&path)?, relative, header)?;
            } else {
                // Read by anyone, run by anyone when it is a program:
                // whoever built it may have had a stricter umask.
                let mode = if header.permissions & 0o100 != 0 {
                    0o755
                } else {
                    0o644
                };
                image.push_file_from_path(&path, relative, NodeHeader::new(mode, 0, 0, time))?;
            }
        }
        let file =
            fs::File::create(out).with_context(|| format!("cannot write {}", out.display()))?;
        let mut file = BufWriter::new(file);
        file.write_all(&head)?;
        image
            .write_with_offset(&mut file, head.len() as u64)
            .context("cannot write the file system")?;
        file.flush()?;
        fs::set_permissions(out, fs::Permissions::from_mode(0o755))?;
        println!(
            "wrote {} ({} files and folders)",
            out.display(),
            entries.len()
        );
        Ok(())
    }

    /// Every path under `dir`, relative to `root`, parents before children.
    fn walk(root: &Path, dir: &Path, out: &mut Vec<std::path::PathBuf>) -> anyhow::Result<()> {
        for entry in fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
            let entry = entry?;
            let path = entry.path();
            out.push(path.strip_prefix(root)?.to_owned());
            if entry.file_type()?.is_dir() {
                walk(root, &path, out)?;
            }
        }
        Ok(())
    }

    /// Where the runtime ends and the file system begins: the end of the
    /// runtime's section headers, the last thing in an ELF file.
    fn image_offset(appimage: &[u8]) -> anyhow::Result<u64> {
        let field = |at: usize, len: usize| -> anyhow::Result<u64> {
            let bytes = appimage
                .get(at..at + len)
                .context("the AppImage's runtime is cut short")?;
            let mut wide = [0u8; 8];
            wide[..len].copy_from_slice(bytes);
            Ok(u64::from_le_bytes(wide))
        };
        if appimage.get(4..6) != Some(&[2, 1]) {
            bail!("the AppImage's runtime is not a 64-bit little-endian program");
        }
        // e_shoff, e_shentsize, e_shnum
        Ok(field(0x28, 8)? + field(0x3a, 2)? * field(0x3c, 2)?)
    }

    /// Whether any file in the AppImage holds `marker`.
    pub fn holds(appimage: &[u8], marker: &[u8]) -> anyhow::Result<bool> {
        let mut reader = Cursor::new(appimage);
        let offset = image_offset(appimage)?;
        reader.seek(SeekFrom::Start(0))?;
        let image = FilesystemReader::from_reader_with_offset(reader, offset)
            .context("cannot read the AppImage's file system")?;
        for node in image.files() {
            if let InnerNode::File(file) = &node.inner {
                let mut bytes = Vec::new();
                image
                    .file(file)
                    .reader()
                    .read_to_end(&mut bytes)
                    .with_context(|| format!("cannot read {}", node.fullpath.display()))?;
                if bytes.windows(marker.len()).any(|w| w == marker) {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

fn signing_key() -> anyhow::Result<SigningKey> {
    let hex_seed =
        std::env::var(KEY_ENV).with_context(|| format!("set {KEY_ENV} to the signing key"))?;
    if hex_seed.trim() == "test" {
        return Ok(pace_update::test_signing_key());
    }
    let mut seed = [0u8; 32];
    hex::decode_to_slice(hex_seed.trim(), &mut seed)
        .with_context(|| format!("{KEY_ENV} is not 64 hex digits"))?;
    Ok(SigningKey::from_bytes(&seed))
}

#[cfg(unix)]
fn write_secret(path: &PathBuf, text: &str) -> anyhow::Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("cannot create {} (does it already exist?)", path.display()))?;
    writeln!(file, "{text}")?;
    Ok(())
}

#[cfg(not(unix))]
fn write_secret(path: &PathBuf, text: &str) -> anyhow::Result<()> {
    fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))
}
