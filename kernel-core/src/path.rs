//! Paths.

use alloc::string::String;

use abi::Errno;

use crate::fallible::{try_append_text, try_copy_text};

/// A path that starts at the root directory and goes straight to its end,
/// without empty, `.` or `..` components.
#[derive(Debug, PartialEq, Eq)]
pub struct AbsolutePath {
    /// A slash before each component, so nothing for the root directory.
    text: String,
}

impl AbsolutePath {
    /// The root directory.
    #[must_use]
    pub const fn root() -> Self {
        Self {
            text: String::new(),
        }
    }

    /// Copies the path.
    ///
    /// # Errors
    /// [`Errno::NoMemory`].
    pub fn try_clone(&self) -> Result<Self, Errno> {
        let text = try_copy_text(&self.text)?;
        Ok(Self { text })
    }

    /// What `path` means to a program whose working directory is `self`.
    ///
    /// # Errors
    /// [`Errno::NoMemory`].
    pub fn join(&self, path: &str) -> Result<Self, Errno> {
        let mut joined = if path.starts_with('/') {
            Self::root()
        } else {
            self.try_clone()?
        };
        for component in path.split('/') {
            match component {
                "" | "." => {}
                ".." => joined.leave(),
                name => joined.enter(name)?,
            }
        }
        Ok(joined)
    }

    fn enter(&mut self, name: &str) -> Result<(), Errno> {
        try_append_text(&mut self.text, "/")?;
        try_append_text(&mut self.text, name)
    }

    /// The parent of the root directory is the root directory itself.
    fn leave(&mut self) {
        let parent_length = self.text.rfind('/').unwrap_or_default();
        self.text.truncate(parent_length);
    }

    /// The path as programs write it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        if self.text.is_empty() {
            "/"
        } else {
            &self.text
        }
    }

    /// The directory that this is in, and its name there.
    ///
    /// # Errors
    /// [`Errno::InvalidArgument`] for the root directory, which is in no other,
    /// and [`Errno::NoMemory`].
    pub fn split_last(&self) -> Result<(Self, &str), Errno> {
        let (directory, name) = self.text.rsplit_once('/').ok_or(Errno::InvalidArgument)?;
        let text = try_copy_text(directory)?;
        Ok((Self { text }, name))
    }

    /// The names that lead here from `ancestor`. `None` if none do.
    #[must_use]
    pub fn components_below(&self, ancestor: &str) -> Option<impl Iterator<Item = &str>> {
        let rest = self.text.strip_prefix(ancestor.trim_end_matches('/'))?;
        let is_below = rest.is_empty() || rest.starts_with('/');
        is_below.then(|| rest.split('/').skip(1))
    }
}

#[cfg(test)]
mod tests {
    use super::AbsolutePath;
    use abi::Errno;
    use std::vec::Vec;

    fn absolute(path: &str) -> AbsolutePath {
        AbsolutePath::root().join(path).unwrap()
    }

    fn components<'a>(path: &'a AbsolutePath, ancestor: &str) -> Option<Vec<&'a str>> {
        path.components_below(ancestor).map(Iterator::collect)
    }

    #[test]
    fn relative_paths_start_at_the_working_directory() {
        assert_eq!(absolute("/home").join("a/b"), Ok(absolute("/home/a/b")));
    }

    #[test]
    fn absolute_paths_ignore_the_working_directory() {
        assert_eq!(absolute("/home").join("/tmp"), Ok(absolute("/tmp")));
    }

    #[test]
    fn dots_and_extra_slashes_disappear() {
        let cases = [
            ("/bin/../tmp/x", "/tmp/x"),
            ("/./tmp//x/", "/tmp/x"),
            ("//", "/"),
            ("/tmp/..", "/"),
            ("/a/b/../../c", "/c"),
        ];
        for (path, expected) in cases {
            assert_eq!(absolute(path).as_str(), expected);
        }
    }

    #[test]
    fn the_root_directory_is_its_own_parent() {
        assert_eq!(absolute("/../..").as_str(), "/");
        assert_eq!(absolute("/../tmp").as_str(), "/tmp");
    }

    #[test]
    fn a_path_splits_into_directory_and_name() {
        let path = absolute("/tmp/dir/file");
        assert_eq!(path.split_last(), Ok((absolute("/tmp/dir"), "file")));
        let path = absolute("/tmp");
        assert_eq!(path.split_last(), Ok((AbsolutePath::root(), "tmp")));
    }

    #[test]
    fn the_root_directory_has_no_name() {
        let split = AbsolutePath::root();
        assert_eq!(split.split_last(), Err(Errno::InvalidArgument));
    }

    #[test]
    fn components_are_counted_from_an_ancestor() {
        let path = absolute("/dev/disk/first");
        assert_eq!(components(&path, "/").unwrap(), ["dev", "disk", "first"]);
        assert_eq!(components(&path, "/dev").unwrap(), ["disk", "first"]);
        assert_eq!(components(&path, "/dev/disk/first").unwrap(), [""; 0]);
        assert_eq!(components(&AbsolutePath::root(), "/").unwrap(), [""; 0]);
    }

    #[test]
    fn a_longer_name_is_not_below_a_shorter_one() {
        assert_eq!(components(&absolute("/device"), "/dev"), None);
        assert_eq!(components(&absolute("/tmp"), "/dev"), None);
    }
}
