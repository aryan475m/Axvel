//! Versioned artifact storage (BLAKE3-deduplicated) and anchored inline review comments.

pub mod error;
pub mod model;
pub mod store;

pub use error::ArtifactError;
pub use model::{
    AddCommentRequest, ArtifactComment, ArtifactDocument, ArtifactKind, ArtifactStatus,
    ArtifactSummary, ArtifactVersion, CreateArtifactRequest,
};
pub use store::ArtifactStore;
