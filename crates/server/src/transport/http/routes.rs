use crate::transport::api;
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware;
use axum::routing::{delete, get, post, put};
use engine::SharedState;
use engine::auth;
use providers::proxy;

pub fn landing_router(shared_pool: SharedState) -> Router<()> {
    let router = Router::new()
        .route("/", get(crate::transport::http::serve_landing))
        .route(
            "/bansos",
            get(|| async { crate::transport::http::serve_static_file("bansos.html").await }),
        )
        .route(
            "/status",
            get(|| async { crate::transport::http::serve_static_file("status.html").await }),
        )
        .route(
            "/logs",
            get(|| async { crate::transport::http::serve_static_file("logs.html").await }),
        )
        .route(
            "/signin",
            get(|| async { crate::transport::http::serve_static_file("login-page.html").await }),
        )
        .route(
            "/login",
            get(|| async {
                (
                    axum::http::StatusCode::PERMANENT_REDIRECT,
                    [(axum::http::header::LOCATION, "/signin")],
                )
            }),
        )
        .route(
            "/checkapikey",
            get(|| async { crate::transport::http::serve_static_file("checkapikey.html").await }),
        )
        .route(
            "/keycheck",
            get(|| async {
                (
                    axum::http::StatusCode::PERMANENT_REDIRECT,
                    [(axum::http::header::LOCATION, "/checkapikey")],
                )
            }),
        )
        .route("/landing", get(crate::transport::http::redirect_to_landing))
        .route(
            "/landing/",
            get(crate::transport::http::redirect_to_landing),
        )
        .route("/home", get(crate::transport::http::redirect_to_landing))
        .route("/home/", get(crate::transport::http::redirect_to_landing))
        .route(
            "/landing.html",
            get(crate::transport::http::redirect_to_landing),
        )
        .route(
            "/index.html",
            get(crate::transport::http::redirect_to_landing),
        );
    router.with_state(shared_pool)
}

pub fn dashboard_router(shared_pool: SharedState, app_state: proxy::AppState) -> Router<()> {
    let inner = Router::new()
        .route("/session", post(api::dashboard_session))
        .route("/login", post(api::dashboard_login))
        .route("/logout", post(api::dashboard_logout))
        .route("/keycheck", post(api::keycheck_dashboard))
        .route("/user/session", post(api::dashboard_user_session))
        .route("/session/me", get(api::session_me))
        .route(
            "/keys",
            get(api::list_api_keys).post(api::create_api_key_handler),
        )
        .route("/keys/bulk", post(api::bulk_api_keys))
        .route(
            "/keys/defaults",
            get(api::get_key_defaults).put(api::put_key_defaults),
        )
        .route(
            "/keys/{id}",
            axum::routing::delete(api::delete_api_key).put(api::update_api_key),
        )
        .route("/keys/{id}/check", post(api::check_api_key))
        .route("/keys/{id}/usage", get(api::key_usage))
        .route("/keys/{id}/reveal", post(api::reveal_api_key))
        .route("/keys/{id}/regenerate", post(api::regenerate_api_key))
        .route("/keys/{id}/bansos-public", put(api::set_bansos_public))
        .route("/providers", get(api::list_providers))
        .route("/providers/health", get(api::get_provider_health))
        .route("/providers/export", get(api::export_providers))
        .route(
            "/providers/{id}/test",
            post(api::validation::test_provider).layer(middleware::from_fn(auth::probe_rate_limit)),
        )
        .route(
            "/providers/test",
            post(api::validation::test_provider_preflight)
                .layer(middleware::from_fn(auth::probe_rate_limit)),
        )
        .route(
            "/providers/preflight/models",
            post(api::preflight_list_models).layer(middleware::from_fn(auth::probe_rate_limit)),
        )
        .route(
            "/providers/preflight/models/{mid}/test",
            post(api::preflight_test_model).layer(middleware::from_fn(auth::probe_rate_limit)),
        )
        .route(
            "/providers/{id}/models",
            post(api::fetch_provider_models).layer(middleware::from_fn(auth::probe_rate_limit)),
        )
        .route(
            "/providers/{id}/models/list",
            get(api::list_provider_models),
        )
        .route("/usages", get(api::list_usages))
        .route(
            "/playground/sessions",
            get(api::playground_list_sessions)
                .post(api::playground_create_session)
                .delete(api::playground_clear_sessions),
        )
        .route(
            "/playground/sessions/{id}",
            get(api::playground_get_session)
                .put(api::playground_update_session)
                .delete(api::playground_delete_session),
        )
        .route(
            "/playground/sessions/{id}/messages",
            post(api::playground_append_message).delete(api::playground_clear_messages),
        )
        .route(
            "/playground/sessions/{id}/messages/{mid}",
            delete(api::playground_delete_message),
        )
        .route(
            "/playground/projects",
            get(api::playground_list_projects).post(api::playground_create_project),
        )
        .route(
            "/playground/projects/{id}",
            put(api::playground_update_project).delete(api::playground_delete_project),
        )
        .route(
            "/playground/folders",
            get(api::playground_list_folders).post(api::playground_create_folder),
        )
        .route(
            "/playground/folders/{id}",
            put(api::playground_update_folder).delete(api::playground_delete_folder),
        )
        .route(
            "/playground/attachments",
            post(api::playground_upload_attachment)
                .layer(DefaultBodyLimit::max(api::MAX_ATTACHMENT_BODY_BYTES)),
        )
        .route(
            "/playground/attachments/{id}",
            get(api::playground_get_attachment).delete(api::playground_delete_attachment),
        )
        .route(
            "/playground/attachments/{id}/raw",
            get(api::playground_attachment_raw),
        )
        .route("/audit", get(api::list_audit))
        .route(
            "/notifications",
            get(api::notifications::list_notifications),
        )
        .route(
            "/notifications/stream",
            get(api::notifications::stream_notifications),
        )
        .route(
            "/notifications/read",
            post(api::notifications::mark_notification_read),
        )
        .route(
            "/notifications/read-all",
            post(api::notifications::mark_all_notifications_read),
        )
        .route(
            "/notifications/clear-read",
            post(api::notifications::clear_read_notifications),
        )
        .route(
            "/notifications/{id}",
            delete(api::notifications::delete_notification),
        )
        .route("/stats", get(api::get_stats))
        .route("/backups", get(api::list_backups).post(api::create_backup))
        .route("/backups/restore", post(api::stage_restore))
        .route(
            "/backups/pending",
            axum::routing::delete(api::cancel_pending_restore),
        )
        .route("/storage", get(api::storage_stats))
        .route("/storage/prune-usage", post(api::prune_usage))
        .route("/storage/purge-cache", post(api::purge_cache))
        .route("/stats/breakdown", get(api::get_breakdown))
        .route(
            "/sync/targets",
            get(api::sync_list_targets).post(api::sync_create_target),
        )
        .route(
            "/sync/targets/{id}",
            put(api::sync_update_target).delete(api::sync_delete_target),
        )
        .route("/sync/targets/{id}/run", post(api::sync_run_one))
        .route("/sync/targets/{id}/test", post(api::sync_test_target))
        .route("/sync/run", post(api::sync_run_all))
        .route(
            "/sync/settings",
            get(api::sync_get_settings).put(api::sync_put_settings),
        )
        .route("/prices/import/preview", post(api::import_preview))
        .route("/prices/import/apply", post(api::import_apply))
        .route("/estimate", post(api::estimate))
        .merge(
            Router::new()
                .route(
                    "/config/export",
                    post(api::config_export)
                        .layer(DefaultBodyLimit::max(api::CONFIG_BODY_LIMIT_BYTES)),
                )
                .route(
                    "/config/import",
                    post(api::config_import)
                        .layer(DefaultBodyLimit::max(api::CONFIG_BODY_LIMIT_BYTES)),
                )
                .route("/active", get(api::get_active))
                .route("/proxies", get(api::list_proxies).post(api::create_proxy))
                .route(
                    "/proxies/{id}",
                    put(api::update_proxy).delete(api::delete_proxy),
                )
                .route("/proxies/bulk_delete", post(api::bulk_delete_proxies))
                .route("/proxies/bulk", post(api::bulk_add_proxies))
                .route("/proxies/bulk_append", post(api::bulk_append_proxy))
                .route("/proxies/assign", post(api::assign_providers))
                .route("/proxies/deploy", post(api::deploy_relay))
                .route("/proxies/relay-code", get(api::relay_code_handler))
                .route("/providers", post(api::create_provider_handler))
                .route(
                    "/providers/{id}",
                    put(api::update_provider).delete(api::delete_provider),
                )
                .route("/providers/import", post(api::import_providers))
                .route("/providers/breakers", get(api::provider_breaker_status))
                .route("/providers/{id}/keys", post(api::add_provider_key))
                .route(
                    "/providers/{id}/keys/{key_id}",
                    put(api::update_provider_key).delete(api::delete_provider_key),
                )
                .route(
                    "/providers/{id}/key",
                    put(api::update_provider_primary_key).delete(api::clear_provider_primary_key),
                )
                .route(
                    "/providers/{id}/models/bulk",
                    post(api::bulk_provider_models),
                )
                .route(
                    "/providers/{id}/models/{mid}/test",
                    post(api::test_provider_model),
                )
                .route("/oauth/providers", get(api::list_oauth_providers))
                .route("/oauth/{provider}/connect", post(api::start_oauth_connect))
                .route("/oauth/{provider}/callback", get(api::oauth_callback))
                .route(
                    "/oauth/{provider}/secret",
                    get(api::get_oauth_secret).put(api::set_oauth_secret),
                )
                .route("/oauth/{provider}", delete(api::disconnect_oauth))
                .route(
                    "/oauth/{provider}/connection/{id}",
                    delete(api::disconnect_oauth_connection),
                )
                .route(
                    "/oauth/{provider}/models",
                    get(api::list_oauth_models).post(api::add_oauth_model),
                )
                .route("/oauth/{provider}/models/bulk", put(api::bulk_oauth_models))
                .route(
                    "/oauth/{provider}/models/{mid}",
                    put(api::set_oauth_model_enabled).delete(api::delete_oauth_model),
                )
                .route(
                    "/oauth/{provider}/models/{mid}/test",
                    post(api::test_oauth_model),
                )
                .route("/oauth/{provider}/test", post(api::test_oauth_provider))
                .route(
                    "/playground/chat",
                    post(api::playground_chat)
                        .layer(DefaultBodyLimit::max(proxy::MAX_REQUEST_BODY_BYTES))
                        .layer(middleware::from_fn(auth::playground_rate_limit)),
                )
                .route(
                    "/playground/speech",
                    post(api::playground_speech)
                        .layer(middleware::from_fn(auth::playground_rate_limit)),
                )
                .route(
                    "/sync/apply",
                    post(api::sync_apply)
                        .layer(DefaultBodyLimit::max(api::MAX_SYNC_BODY_BYTES))
                        .layer(middleware::from_fn(auth::probe_rate_limit)),
                )
                .route(
                    "/keys/{id}/footer",
                    get(api::get_api_key_footer).put(api::set_api_key_footer),
                )
                .route(
                    "/playground/research",
                    post(api::playground_research)
                        .layer(DefaultBodyLimit::max(proxy::MAX_REQUEST_BODY_BYTES)),
                )
                .route("/usages/stream", get(api::stream_usages))
                .route("/catalog", get(api::get_catalog))
                .route("/catalog/provider/{id}", put(api::update_provider_model))
                .route(
                    "/catalog/provider/{id}/clone",
                    post(api::clone_provider_model),
                )
                .route(
                    "/catalog/provider/{id}/model",
                    post(api::add_provider_model),
                )
                .route(
                    "/catalog/provider/{id}/model/{mid}",
                    delete(api::delete_provider_model),
                )
                .route(
                    "/catalog/provider/{id}/enabled",
                    put(api::set_provider_model_enabled),
                )
                .route("/user/catalog", get(api::get_user_catalog))
                .route(
                    "/catalog/provider/{id}/reset",
                    put(api::reset_provider_model),
                )
                .route(
                    "/user/catalog/provider/{id}",
                    put(api::update_user_provider_model),
                )
                .route("/user/usage", get(api::get_user_usage))
                .route("/user/usages/stream", get(api::stream_user_usages))
                .route("/footer", get(api::get_footer).put(api::set_footer))
                .route(
                    "/settings/limits",
                    get(api::list_limits).put(api::update_limit),
                )
                .route(
                    "/prices",
                    get(api::list_prices)
                        .put(api::put_price)
                        .delete(api::delete_price),
                )
                .route(
                    "/prompt-library",
                    get(api::list_prompts).post(api::create_prompt),
                )
                .route(
                    "/prompt-library/{id}",
                    put(api::update_prompt).delete(api::delete_prompt),
                )
                .with_state(app_state),
        )
        .with_state(shared_pool.clone());
    guarded(inner, shared_pool)
        .layer(middleware::from_fn(api::sync_change_mw))
        .fallback(crate::transport::http::pages::api_not_found)
}

pub fn guarded<S: Clone + Send + Sync + 'static>(
    router: Router<S>,
    pool: SharedState,
) -> Router<S> {
    router.layer(middleware::from_fn({
        move |req: axum::extract::Request, next: axum::middleware::Next| {
            let pool = pool.clone();
            async move { auth::dashboard_csrf_guard(axum::extract::State(pool), req, next).await }
        }
    }))
}
