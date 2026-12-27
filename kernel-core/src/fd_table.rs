//! The numbers by which a program knows its open files.

use alloc::sync::Arc;
use alloc::vec::Vec;

use abi::Errno;

use crate::fallible::{try_collect, try_push};

/// How many files a program can have open at once.
const FILES_MAX: usize = 256;

/// The open files of one program. Its copies share them.
///
/// Methods that take an `Arc` may drop it, which closes the file if it was the
/// last one.
#[derive(Debug)]
pub struct FdTable<F> {
    files: Vec<Option<Arc<F>>>,
}

impl<F> FdTable<F> {
    /// No open files.
    #[must_use]
    pub const fn new() -> Self {
        Self { files: Vec::new() }
    }

    /// Gives a file the lowest free number.
    ///
    /// # Errors
    /// [`Errno::NoMemory`], also if there are too many open files.
    pub fn insert(&mut self, file: Arc<F>) -> Result<usize, Errno> {
        let free = self.files.iter().position(Option::is_none);
        let fd = free.unwrap_or(self.files.len());
        if fd >= FILES_MAX {
            return Err(Errno::NoMemory);
        }
        *self.slot(fd)? = Some(file);
        Ok(fd)
    }

    /// Gives a file the number `fd`. Returns the file that had it before.
    ///
    /// # Errors
    /// [`Errno::InvalidArgument`] if the number is too large, and
    /// [`Errno::NoMemory`].
    pub fn replace(&mut self, fd: usize, file: Arc<F>) -> Result<Option<Arc<F>>, Errno> {
        if fd >= FILES_MAX {
            return Err(Errno::InvalidArgument);
        }
        Ok(self.slot(fd)?.replace(file))
    }

    fn slot(&mut self, fd: usize) -> Result<&mut Option<Arc<F>>, Errno> {
        while fd >= self.files.len() {
            try_push(&mut self.files, None)?;
        }
        Ok(&mut self.files[fd])
    }

    /// The file with the number `fd`.
    ///
    /// # Errors
    /// [`Errno::InvalidArgument`] if there is none.
    pub fn get(&self, fd: usize) -> Result<Arc<F>, Errno> {
        let slot = self.files.get(fd).ok_or(Errno::InvalidArgument)?;
        slot.clone().ok_or(Errno::InvalidArgument)
    }

    /// Frees the number `fd`. Returns the file that had it.
    ///
    /// # Errors
    /// [`Errno::InvalidArgument`] if there is none.
    pub fn remove(&mut self, fd: usize) -> Result<Arc<F>, Errno> {
        let slot = self.files.get_mut(fd).ok_or(Errno::InvalidArgument)?;
        slot.take().ok_or(Errno::InvalidArgument)
    }

    /// A copy, which shares the files.
    ///
    /// # Errors
    /// [`Errno::NoMemory`].
    pub fn try_clone(&self) -> Result<Self, Errno> {
        let files = try_collect(self.files.iter().cloned().map(Ok))?;
        Ok(Self { files })
    }
}

impl<F> Default for FdTable<F> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{FILES_MAX, FdTable};
    use abi::Errno;
    use alloc::sync::Arc;

    fn table_of(names: &[&'static str]) -> FdTable<&'static str> {
        let mut table = FdTable::new();
        for &name in names {
            let _ = table.insert(Arc::new(name)).unwrap();
        }
        table
    }

    #[test]
    fn files_get_the_lowest_free_number() {
        let mut table = table_of(&["zero", "one", "two"]);
        assert_eq!(*table.remove(1).unwrap(), "one");
        assert_eq!(table.insert(Arc::new("new")), Ok(1));
        assert_eq!(table.insert(Arc::new("last")), Ok(3));
        assert_eq!(*table.get(1).unwrap(), "new");
    }

    #[test]
    fn unused_numbers_are_refused() {
        let mut table = table_of(&["zero", "one"]);
        let _ = table.remove(0).unwrap();
        for fd in [0, 2, FILES_MAX, usize::MAX] {
            assert_eq!(table.get(fd), Err(Errno::InvalidArgument));
            assert_eq!(table.remove(fd), Err(Errno::InvalidArgument));
        }
    }

    #[test]
    fn replacing_returns_the_old_file() {
        let mut table = table_of(&["zero"]);
        let old = table.replace(0, Arc::new("new")).unwrap();
        assert_eq!(old.as_deref(), Some(&"zero"));
        assert_eq!(*table.get(0).unwrap(), "new");
    }

    #[test]
    fn replacing_can_skip_numbers() {
        let mut table = table_of(&["zero"]);
        assert_eq!(table.replace(5, Arc::new("five")), Ok(None));
        assert_eq!(table.get(3), Err(Errno::InvalidArgument));
        assert_eq!(table.insert(Arc::new("one")), Ok(1));
    }

    #[test]
    fn a_full_table_takes_no_more_files() {
        let mut table = FdTable::new();
        for fd in 0..FILES_MAX {
            assert_eq!(table.insert(Arc::new(fd)), Ok(fd));
        }
        assert_eq!(table.insert(Arc::new(0)), Err(Errno::NoMemory));
        assert_eq!(
            table.replace(FILES_MAX, Arc::new(0)),
            Err(Errno::InvalidArgument)
        );
    }

    #[test]
    fn a_refused_file_is_dropped() {
        let mut table = table_of(&[""; FILES_MAX]);
        let file = Arc::new("refused");
        assert_eq!(table.insert(Arc::clone(&file)), Err(Errno::NoMemory));
        assert_eq!(Arc::strong_count(&file), 1);
    }

    #[test]
    fn a_copy_shares_the_files() {
        let table = table_of(&["zero"]);
        let copy = table.try_clone().unwrap();
        assert!(Arc::ptr_eq(&table.get(0).unwrap(), &copy.get(0).unwrap()));
    }
}
