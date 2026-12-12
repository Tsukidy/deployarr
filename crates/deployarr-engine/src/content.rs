use std::io;

use deployarr_core::action::ContentRef;

/// Turns a [`ContentRef`] into its bytes.
///
/// A step file and a `RunPowerShell` script name their content with a
/// `ContentRef`. The agent reads it from its local content folder, and the
/// tests read it from [`crate::fake::FakeContent`].
pub trait ContentSource {
    /// The bytes that `content` names.
    ///
    /// # Errors
    ///
    /// An error of kind [`io::ErrorKind::NotFound`] when the source holds no
    /// content by that name, and any other error when it cannot read it.
    fn read(&self, content: &ContentRef) -> io::Result<Vec<u8>>;
}
