pub mod gateway;
pub mod pages;
pub mod routes;
pub use gateway::{gateway_router, ops_router};
pub use pages::{
    DASHBOARD_SLUGS, RETIRED_DASHBOARD_SLUGS, no_cache_mw, redirect_retired_slug,
    redirect_to_landing, serve_dashboard, serve_landing, serve_static_file, serve_static_or_404,
    serve_user_dashboard,
};
pub use routes::{dashboard_router, landing_router};
