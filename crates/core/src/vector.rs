//! Shared three-dimensional vector representation used by static data and space.
//! Mirrors the component layout of carbonengine Vector3d; no database, vector
//! algorithms, simulation state or actor behaviour is implemented here.

/// Three double-precision spatial components in their supplied coordinate system.
pub type V3 = [f64; 3];
