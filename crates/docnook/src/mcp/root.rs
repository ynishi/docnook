//! The one directory the MCP server's file tools reach into: [`Root`].
//!
//! A tool that reads a file to add it, or writes a document to a file, is given a path by
//! something that is not the person who runs the server, and it may be steered by what it
//! read. So a path is not a way to name any file on the machine: it names a file in the
//! directory that was opened when the server started, relative to the handle of that
//! directory, and in nothing else.
//!
//! ```text
//!   path (relative, no `..`) ──> each directory of it opened relative to the one before,
//!                                 without following a symlink
//!        └─ the file: read ──> opened without following a symlink, without blocking
//!                              then asked what it is: a regular file, one hard link,
//!                              not the token's file         (the opened file, not its name)
//!        └─ the file: create ─> created with `O_EXCL`, written in place, no rename
//! ```
//!
//! - **No symlink is followed at all**: not in the middle of a path, not at its end, and not
//!   when it points inside the root. A path that crosses one is refused ([`Refused::Link`]).
//! - **What is opened is asked what it is, after it is opened**, so the answer cannot be of a
//!   different thing than the one that is read: a file that is not regular (a FIFO, a device)
//!   is refused, and so is one with another hard link, which may be a name for a file
//!   outside the root. The files given as `protected` (the token's file) are refused by the
//!   inode they are.
//! - **A file is created only where there is none**, with `O_EXCL`, and is written under its
//!   own name. No file is renamed over another: one that was made after the check is never
//!   replaced. A write that fails removes the file.
//! - **The work runs on the blocking pool**: the file system calls are those of
//!   `cap-std`, which are blocking.
//!
//! On a system that is not Unix, a file cannot be asked what it is as this module asks it,
//! and every file operation is refused with [`Refused::Unsupported`].

use std::ffi::OsStr;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, File, OpenOptions};
use thiserror::Error;

/// Why a path was not taken.
#[derive(Debug, Error)]
pub enum Refused {
    /// The path has no name in it.
    #[error("the path is empty")]
    Empty,
    /// The path is not relative to the root.
    #[error("the path must be relative to the root")]
    Absolute,
    /// The path has `..` in it.
    #[error("the path must not have `..` in it")]
    ParentDir,
    /// A symbolic link is in the path, or something that is not a directory where a directory
    /// is needed. No symbolic link is followed, whatever it points at.
    #[error("the path goes through a symbolic link, or through something that is not a directory")]
    Link,
    /// The file is not a regular file (a directory, a FIFO, a device, a socket).
    #[error("the file is not a regular file")]
    NotRegular,
    /// The file has another name, which may be a name for a file outside the root.
    #[error("the file has more than one hard link")]
    Linked,
    /// The file is one the tools are not allowed to reach.
    #[error("the file is not one the tools may reach")]
    Protected,
    /// There is a file there already, and none is replaced.
    #[error("a file is there already; none is replaced")]
    Exists,
    /// The file is longer than the tool takes.
    #[error("the file is longer than {limit} bytes")]
    TooLarge {
        /// The most bytes taken.
        limit: u64,
    },
    /// This system cannot tell what a file is as the tools need it told.
    #[cfg(not(unix))]
    #[error("the file tools are not available on this system")]
    Unsupported,
}

/// A refusal, or a failure of the file system itself (the file is not there, the permission
/// is not given, the disk is full).
#[derive(Debug, Error)]
pub enum RootError {
    /// The path or the file is not one the tools take.
    #[error(transparent)]
    Refused(#[from] Refused),
    /// The file system failed.
    #[error("the file system failed: {0}")]
    Io(#[from] io::Error),
}

/// Which file a file is: the device and the inode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    dev: i128,
    ino: i128,
}

/// What an opened file is.
#[derive(Clone, Copy, Debug)]
struct Facts {
    regular: bool,
    links: i128,
    identity: Identity,
}

/// The directory the file tools work in.
#[derive(Clone, Debug)]
pub struct Root {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    dir: Dir,
    protected: Vec<Identity>,
}

impl Root {
    /// Opens `directory` as the root. The files in `protected` are refused whatever their
    /// name: they are known by the inode they are, so another name for one (a symlink, a
    /// hard link) is refused as well.
    ///
    /// # Errors
    ///
    /// [`RootError`] when the directory cannot be opened or a protected file cannot be
    /// identified.
    pub async fn open(directory: &Path, protected: &[PathBuf]) -> Result<Self, RootError> {
        let directory = directory.to_path_buf();
        let dir = joined(tokio::task::spawn_blocking(move || {
            Dir::open_ambient_dir(&directory, ambient_authority()).map_err(RootError::from)
        }))
        .await?;
        let mut identities = Vec::with_capacity(protected.len());
        for path in protected {
            identities.extend(identify(path).await?);
        }
        Ok(Self {
            inner: Arc::new(Inner {
                dir,
                protected: identities,
            }),
        })
    }

    /// The bytes of the file at `path` in the root, at most `max` of them.
    ///
    /// # Errors
    ///
    /// [`RootError`]: see [`Refused`] for what is refused.
    pub async fn read(&self, path: &str, max: u64) -> Result<Vec<u8>, RootError> {
        let root = self.clone();
        let path = path.to_owned();
        joined(tokio::task::spawn_blocking(move || {
            root.read_blocking(&path, max)
        }))
        .await
    }

    /// Makes the file at `path` in the root, which must not be there, with `bytes` in it.
    /// The bytes are only what has already been checked against the id they were asked for.
    ///
    /// # Errors
    ///
    /// [`RootError`]: [`Refused::Exists`] when there is a file there already.
    pub async fn create_new(&self, path: &str, bytes: Vec<u8>) -> Result<(), RootError> {
        let root = self.clone();
        let path = path.to_owned();
        joined(tokio::task::spawn_blocking(move || {
            root.create_new_blocking(&path, &bytes)
        }))
        .await
    }

    /// Opens the file at `path` for reading, and asks the open file what it is.
    ///
    /// # Errors
    ///
    /// [`RootError`].
    pub fn open_read(&self, path: &str) -> Result<File, RootError> {
        supported()?;
        let names = components(path)?;
        let (name, parents) = split(&names)?;
        let dir = self.walk(parents)?;
        let file = dir.open_with(name, &read_options()).map_err(through_path)?;
        let facts = facts(&file)?;
        if !facts.regular {
            return Err(Refused::NotRegular.into());
        }
        if facts.links != 1 {
            return Err(Refused::Linked.into());
        }
        if self.inner.protected.contains(&facts.identity) {
            return Err(Refused::Protected.into());
        }
        Ok(file)
    }

    fn read_blocking(&self, path: &str, max: u64) -> Result<Vec<u8>, RootError> {
        let file = self.open_read(path)?;
        let mut bytes = Vec::new();
        file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
        if u64::try_from(bytes.len()).is_ok_and(|length| length > max) {
            return Err(Refused::TooLarge { limit: max }.into());
        }
        Ok(bytes)
    }

    fn create_new_blocking(&self, path: &str, bytes: &[u8]) -> Result<(), RootError> {
        supported()?;
        let names = components(path)?;
        let (name, parents) = split(&names)?;
        let dir = self.walk(parents)?;
        let mut file =
            dir.open_with(name, &create_options())
                .map_err(|error| match error.kind() {
                    io::ErrorKind::AlreadyExists => RootError::Refused(Refused::Exists),
                    _ => through_path(error),
                })?;
        let written = file.write_all(bytes).and_then(|()| file.flush());
        match written {
            Ok(()) => Ok(()),
            Err(error) => {
                // What was made is taken away, so that no half of a document is left under
                // the name; when that fails too, the file system says so.
                drop(file);
                match dir.remove_file(name) {
                    Ok(()) => Err(error.into()),
                    Err(removal) => Err(io::Error::new(
                        error.kind(),
                        format!("{error}; and the partial file could not be removed: {removal}"),
                    )
                    .into()),
                }
            }
        }
    }

    /// The directory the names lead to from the root, each one opened relative to the one
    /// before, none of them a symlink.
    fn walk(&self, names: &[&OsStr]) -> Result<Dir, RootError> {
        let mut dir = self.inner.dir.try_clone()?;
        for name in names {
            dir = dir.open_dir_nofollow(name).map_err(through_path)?;
        }
        Ok(dir)
    }
}

/// The result of work that ran on the blocking pool; a task that did not finish is a failure
/// of the system.
async fn joined<T>(handle: tokio::task::JoinHandle<Result<T, RootError>>) -> Result<T, RootError> {
    match handle.await {
        Ok(result) => result,
        Err(error) => Err(RootError::Io(io::Error::other(error))),
    }
}

/// The names of a path, which must be relative to the root and must not leave it.
fn components(path: &str) -> Result<Vec<&OsStr>, Refused> {
    let mut names = Vec::new();
    for component in Path::new(path).components() {
        match component {
            Component::Prefix(_) | Component::RootDir => return Err(Refused::Absolute),
            Component::ParentDir => return Err(Refused::ParentDir),
            Component::CurDir => {}
            Component::Normal(name) => names.push(name),
        }
    }
    if names.is_empty() {
        return Err(Refused::Empty);
    }
    Ok(names)
}

/// The last name and the directories before it.
fn split<'a, 'b>(names: &'b [&'a OsStr]) -> Result<(&'a OsStr, &'b [&'a OsStr]), Refused> {
    match names.split_last() {
        Some((last, parents)) => Ok((last, parents)),
        None => Err(Refused::Empty),
    }
}

/// What the failure to open a name on the way is: a symlink, or a file where a directory is
/// needed, is a refusal; anything else is the file system's.
fn through_path(error: io::Error) -> RootError {
    if is_link(&error) {
        RootError::Refused(Refused::Link)
    } else {
        RootError::Io(error)
    }
}

/// Whether the error is that of opening a symlink without following it, or a name that is
/// not a directory where one is needed.
#[cfg(unix)]
fn is_link(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(code) if code == rustix::io::Errno::LOOP.raw_os_error()
            || code == rustix::io::Errno::NOTDIR.raw_os_error()
    )
}

#[cfg(not(unix))]
fn is_link(_error: &io::Error) -> bool {
    false
}

/// How a file is opened to be read: without following a symlink, and without waiting for a
/// writer when it is a FIFO (it is refused after it is opened).
fn read_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed());
    }
    options
}

/// How a file is created: only where there is none, readable by its owner only.
fn create_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// What an open file is, asked of the file and not of its name.
#[cfg(unix)]
fn facts<F: std::os::fd::AsFd>(file: &F) -> Result<Facts, RootError> {
    use rustix::fs::{FileType, fstat};
    let stat = fstat(file).map_err(io::Error::from)?;
    Ok(Facts {
        regular: FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile,
        links: i128::from(stat.st_nlink),
        identity: Identity {
            dev: i128::from(stat.st_dev),
            ino: i128::from(stat.st_ino),
        },
    })
}

#[cfg(not(unix))]
fn facts(_file: &File) -> Result<Facts, RootError> {
    Err(Refused::Unsupported.into())
}

/// Whether the file operations can be done here: on a system that is not Unix, a file cannot
/// be asked what it is, and every one of them is refused.
#[cfg(unix)]
fn supported() -> Result<(), Refused> {
    Ok(())
}

#[cfg(not(unix))]
fn supported() -> Result<(), Refused> {
    Err(Refused::Unsupported)
}

/// Which file the path is, by opening it where it is, and asking.
#[cfg(unix)]
async fn identify(path: &Path) -> Result<Option<Identity>, RootError> {
    let file = tokio::fs::File::open(path).await?.into_std().await;
    Ok(Some(facts(&file)?.identity))
}

/// On a system that is not Unix every file operation is refused, so there is no file to keep
/// from them, and the server still starts for the tools that take text.
#[cfg(not(unix))]
async fn identify(_path: &Path) -> Result<Option<Identity>, RootError> {
    Ok(None)
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn root_with(setup: impl FnOnce(&Path)) -> (tempfile::TempDir, Root) {
        let directory = tempfile::tempdir().expect("a temporary directory");
        setup(directory.path());
        let dir = Dir::open_ambient_dir(directory.path(), ambient_authority()).expect("opens");
        let root = Root {
            inner: Arc::new(Inner {
                dir,
                protected: Vec::new(),
            }),
        };
        (directory, root)
    }

    /// The directory of a path and the name in it, for the fixtures: they are made through
    /// the same library the module uses, relative to the directory they are in.
    fn parent_and_name(path: &Path) -> (Dir, &OsStr) {
        let parent = path.parent().expect("a parent");
        let name = path.file_name().expect("a name");
        let dir = Dir::open_ambient_dir(parent, ambient_authority()).expect("opens");
        (dir, name)
    }

    fn write(path: &Path, text: &str) {
        let (dir, name) = parent_and_name(path);
        dir.write(name, text).expect("written");
    }

    fn read(path: &Path) -> String {
        let (dir, name) = parent_and_name(path);
        dir.read_to_string(name).expect("read")
    }

    fn mkdir(path: &Path) {
        let (dir, name) = parent_and_name(path);
        dir.create_dir(name).expect("a directory");
    }

    fn remove(path: &Path) {
        let (dir, name) = parent_and_name(path);
        dir.remove_file(name).expect("removed");
    }

    fn mode(path: &Path) -> u32 {
        use cap_std::fs::PermissionsExt;
        let (dir, name) = parent_and_name(path);
        dir.symlink_metadata(name)
            .expect("metadata")
            .permissions()
            .mode()
    }

    #[test]
    fn what_a_path_may_name() {
        let names = |path: &str| {
            components(path).map(|names| {
                names
                    .iter()
                    .map(|name| name.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(names("a.txt").expect("names"), ["a.txt"]);
        assert_eq!(names("a/b/c.txt").expect("names"), ["a", "b", "c.txt"]);
        assert_eq!(names("./a//b/").expect("names"), ["a", "b"]);
        assert!(matches!(names(""), Err(Refused::Empty)));
        assert!(matches!(names("."), Err(Refused::Empty)));
        assert!(matches!(names("/etc/hosts"), Err(Refused::Absolute)));
        assert!(matches!(names("../a"), Err(Refused::ParentDir)));
        assert!(matches!(names("a/../b"), Err(Refused::ParentDir)));
        assert!(matches!(names("a/.."), Err(Refused::ParentDir)));
    }

    #[test]
    fn a_regular_file_in_the_root_is_read() {
        let (_directory, root) = root_with(|path| {
            mkdir(&path.join("sub"));
            write(&path.join("a.txt"), "hello");
            write(&path.join("sub/b.txt"), "inside");
        });
        let text_of = |path: &str| {
            let mut text = String::new();
            root.open_read(path)?.read_to_string(&mut text)?;
            Ok::<_, RootError>(text)
        };
        assert_eq!(text_of("a.txt").expect("read"), "hello");
        assert_eq!(text_of("sub/b.txt").expect("read"), "inside");
        assert_eq!(text_of("./sub/./b.txt").expect("read"), "inside");
        assert!(matches!(
            text_of("missing.txt"),
            Err(RootError::Io(error)) if error.kind() == io::ErrorKind::NotFound
        ));
    }

    #[test]
    fn no_symlink_is_followed() {
        let outside = tempfile::tempdir().expect("a directory outside");
        write(&outside.path().join("secret.txt"), "outside");
        let (_directory, root) = root_with(|path| {
            write(&path.join("inside.txt"), "inside");
            mkdir(&path.join("real"));
            write(&path.join("real/file.txt"), "in a directory");
            // To a file outside, to a file inside, to a directory outside and inside.
            symlink(outside.path().join("secret.txt"), path.join("out-file")).expect("a link");
            symlink(path.join("inside.txt"), path.join("in-file-absolute")).expect("a link");
            symlink("inside.txt", path.join("in-file-relative")).expect("a link");
            symlink(outside.path(), path.join("out-dir")).expect("a link");
            symlink("real", path.join("in-dir")).expect("a link");
            symlink("../", path.join("up")).expect("a link");
        });
        for path in [
            "out-file",
            "in-file-absolute",
            "in-file-relative",
            "out-dir/secret.txt",
            "in-dir/file.txt",
            "up/inside.txt",
        ] {
            assert!(
                matches!(root.open_read(path), Err(RootError::Refused(Refused::Link))),
                "{path}"
            );
        }
        // The same names, for creating.
        for path in [
            "out-dir/new.txt",
            "in-dir/new.txt",
            "out-file",
            "in-file-relative",
        ] {
            assert!(
                matches!(
                    root.create_new_blocking(path, b"x"),
                    Err(RootError::Refused(Refused::Link | Refused::Exists))
                ),
                "{path}"
            );
        }
        assert!(!outside.path().join("new.txt").exists());
        assert_eq!(read(&outside.path().join("secret.txt")), "outside");
    }

    #[test]
    fn a_path_that_leaves_the_root_is_refused() {
        let (_directory, root) = root_with(|path| write(&path.join("a.txt"), "x"));
        assert!(matches!(
            root.open_read("../a.txt"),
            Err(RootError::Refused(Refused::ParentDir))
        ));
        assert!(matches!(
            root.open_read("/etc/hostname"),
            Err(RootError::Refused(Refused::Absolute))
        ));
        assert!(matches!(
            root.open_read(""),
            Err(RootError::Refused(Refused::Empty))
        ));
        assert!(matches!(
            root.create_new_blocking("../new.txt", b"x"),
            Err(RootError::Refused(Refused::ParentDir))
        ));
    }

    #[test]
    fn only_a_regular_file_with_one_link_is_read() {
        let outside = tempfile::tempdir().expect("a directory outside");
        write(&outside.path().join("target.txt"), "outside");
        let (_directory, root) = root_with(|path| {
            mkdir(&path.join("dir"));
            std::fs::hard_link(outside.path().join("target.txt"), path.join("linked.txt"))
                .expect("a hard link");
            rustix::fs::mknodat(
                rustix::fs::CWD,
                path.join("pipe"),
                rustix::fs::FileType::Fifo,
                rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
                0,
            )
            .expect("a FIFO");
        });
        assert!(matches!(
            root.open_read("dir"),
            Err(RootError::Refused(Refused::NotRegular))
        ));
        // A FIFO is not waited for.
        assert!(matches!(
            root.open_read("pipe"),
            Err(RootError::Refused(Refused::NotRegular))
        ));
        assert!(matches!(
            root.open_read("linked.txt"),
            Err(RootError::Refused(Refused::Linked))
        ));
    }

    #[test]
    fn a_file_is_made_only_where_there_is_none() {
        let (directory, root) = root_with(|path| {
            mkdir(&path.join("sub"));
            write(&path.join("taken.txt"), "first");
        });
        root.create_new_blocking("new.txt", b"hello").expect("made");
        root.create_new_blocking("sub/deeper.txt", b"in a directory")
            .expect("made");
        assert_eq!(read(&directory.path().join("new.txt")), "hello");
        assert_eq!(
            read(&directory.path().join("sub/deeper.txt")),
            "in a directory"
        );
        assert!(matches!(
            root.create_new_blocking("taken.txt", b"second"),
            Err(RootError::Refused(Refused::Exists))
        ));
        assert_eq!(read(&directory.path().join("taken.txt")), "first");
        // A directory that is not there is not made.
        assert!(matches!(
            root.create_new_blocking("no/such/dir.txt", b"x"),
            Err(RootError::Io(error)) if error.kind() == io::ErrorKind::NotFound
        ));
        // What is made is private to its owner.
        let found = mode(&directory.path().join("new.txt"));
        assert_eq!(found & 0o077, 0, "{found:o}");
    }

    #[test]
    fn a_file_that_is_too_long_is_not_read() {
        let (_directory, root) = root_with(|path| write(&path.join("a.txt"), "0123456789"));
        assert_eq!(root.read_blocking("a.txt", 10).expect("read").len(), 10);
        assert!(matches!(
            root.read_blocking("a.txt", 9),
            Err(RootError::Refused(Refused::TooLarge { limit: 9 }))
        ));
    }

    #[tokio::test]
    async fn the_protected_file_is_refused_by_what_it_is() {
        let directory = tempfile::tempdir().expect("a directory");
        let token = directory.path().join("token");
        write(&token, "throwaway");
        write(&directory.path().join("other.txt"), "other");
        // Another name for it: a symlink is refused as a link, and a hard link as one more link.
        symlink(&token, directory.path().join("alias")).expect("a link");
        std::fs::hard_link(&token, directory.path().join("hard")).expect("a hard link");
        let root = Root::open(directory.path(), &[token]).await.expect("opens");
        assert!(matches!(
            root.read("token", 100).await,
            Err(RootError::Refused(Refused::Linked))
        ));
        // With the extra link gone, the file is refused for being the one that is protected.
        remove(&directory.path().join("hard"));
        assert!(matches!(
            root.read("token", 100).await,
            Err(RootError::Refused(Refused::Protected))
        ));
        assert!(matches!(
            root.read("alias", 100).await,
            Err(RootError::Refused(Refused::Link))
        ));
        assert_eq!(root.read("other.txt", 100).await.expect("read"), b"other");
    }
}
