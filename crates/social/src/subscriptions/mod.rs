//! Account clone-grade grants and revision-fenced deadlines for clone_grade_svc.py.
//! Reads account authority, audit and durable jobs through canonical storage;
//! payment processing and full Alpha gameplay restrictions are not implemented.
pub mod management;
pub mod deadlines;
pub mod subscription_mgr;
pub mod alpha_injector_mgr;
