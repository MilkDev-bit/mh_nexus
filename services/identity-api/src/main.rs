use anyhow::Context;
use identity_api::{router, AppState};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    // `identity-api migrate` aplica migraciones con MIGRATION_DATABASE_URL
    // (rol administrativo). El servidor nunca usa ese rol.
    if std::env::args().nth(1).as_deref() == Some("migrate") {
        let url = std::env::var("MIGRATION_DATABASE_URL").context("MIGRATION_DATABASE_URL")?;
        let pool = mh_db::connect(&url, 1).await?;
        mh_db::migrate(&pool).await?;
        tracing::info!("migraciones aplicadas");
        return Ok(());
    }

    // `identity-api create-admin <correo> "<nombre>" <RFC>`: primer
    // administrador de una razón social. Imprime UNA vez la contraseña
    // temporal; al entrar deberá cambiarla y activar su app autenticadora.
    if std::env::args().nth(1).as_deref() == Some("create-admin") {
        let args: Vec<String> = std::env::args().skip(2).collect();
        let [email, name, rfc] = args.as_slice() else {
            anyhow::bail!("uso: identity-api create-admin <correo> \"<nombre>\" <RFC>");
        };
        let url = std::env::var("MIGRATION_DATABASE_URL").context("MIGRATION_DATABASE_URL")?;
        let pool = mh_db::connect(&url, 1).await?;
        let out = mh_auth::bootstrap::create_admin(&pool, email, name, rfc)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        match out.temporary_password {
            Some(p) => {
                println!("Administrador listo. Contraseña temporal (se muestra una sola vez): {p}")
            }
            None => println!("La cuenta ya tenía contraseña: solo se le otorgó admin."),
        }
        return Ok(());
    }

    let url = std::env::var("DATABASE_URL").context("DATABASE_URL")?;
    let pool = mh_db::connect(&url, 10).await?;
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080);
    // Llave maestra de conectores: ausente = conectores apagados (503);
    // presente pero inválida = no arranca (mejor fallar que aceptar sin cifrar).
    let connector_key = match std::env::var("MH_CONNECTOR_MASTER_KEY") {
        Ok(v) if !v.trim().is_empty() => Some(
            mh_connectors::MasterKey::from_hex(&v).context("MH_CONNECTOR_MASTER_KEY inválida")?,
        ),
        _ => {
            tracing::warn!("MH_CONNECTOR_MASTER_KEY no definida: conectores deshabilitados");
            None
        }
    };
    // Llave del secreto TOTP: ausente = inicio de sesión real deshabilitado
    // (503; los tokens ya emitidos siguen sirviendo); inválida = no arranca.
    let auth_key = match std::env::var("MH_AUTH_MASTER_KEY") {
        Ok(v) if !v.trim().is_empty() => {
            Some(mh_auth::AuthKey::from_hex(&v).context("MH_AUTH_MASTER_KEY inválida")?)
        }
        _ => {
            tracing::warn!(
                "MH_AUTH_MASTER_KEY no definida: alta y verificación de MFA deshabilitadas"
            );
            None
        }
    };
    // PAC: hoy solo 'simulado' (marcado en cada CFDI, sin validez fiscal).
    // Ausente = timbrado deshabilitado (503); valor desconocido = no arranca.
    let pac = mh_invoicing::pac::Pac::from_mode(std::env::var("MH_PAC_MODE").ok().as_deref())
        .map_err(anyhow::Error::msg)?;
    match pac {
        Some(p) => tracing::warn!(
            modo = p.mode(),
            "PAC en modo simulado: CFDI sin validez fiscal"
        ),
        None => tracing::warn!("MH_PAC_MODE no definida: timbrado deshabilitado"),
    }
    let rag = rag_from_env().await?;
    let hub = match std::env::var("REDIS_CACHE_URL") {
        Ok(u) if !u.trim().is_empty() => {
            let env = std::env::var("MH_ENV").unwrap_or_else(|_| "dev".into());
            mh_messaging::hub::Hub::with_redis(&env, &u)
                .await
                .context("REDIS_CACHE_URL: no se pudo conectar para los avisos")?
        }
        _ => {
            tracing::warn!("sin Redis: avisos de mensajería solo dentro de esta instancia");
            mh_messaging::hub::Hub::local()
        }
    };
    // Doble pila: la red privada de Railway resuelve `*.railway.internal` a
    // IPv6 (solo IPv6 en entornos anteriores a oct-2025). `::` acepta IPv4 e
    // IPv6 en Linux; si el contenedor no tiene IPv6, se cae a IPv4.
    let listener = match TcpListener::bind(("::", port)).await {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!(error = %e, "sin IPv6, escuchando solo en IPv4");
            TcpListener::bind(("0.0.0.0", port)).await?
        }
    };
    tracing::info!(port, "identity-api escuchando");
    axum::serve(
        listener,
        router(
            AppState::new(pool.clone(), connector_key)
                .with_pac(pac)
                .with_auth_key(auth_key)
                .with_rag(rag)
                .with_hub(hub),
        ),
    )
    .with_graceful_shutdown(shutdown())
    .await?;
    pool.close().await;
    Ok(())
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    tracing::info!("SIGTERM recibido, cerrando");
}

/// Asistente y documentos. Todo lo externo es opcional y se anuncia:
/// sin `ANTHROPIC_API_KEY` / `VOYAGE_API_KEY` los proveedores son simulados;
/// sin `REDIS_CACHE_URL` no hay caché; sin `REDIS_BROKER_URL` no se encola.
async fn rag_from_env() -> anyhow::Result<identity_api::RagState> {
    use mh_rag::{assistant::Assistant, cache::Cache, embed::Embedder, llm::ChatProvider, EnvName};
    let env_raw = std::env::var("MH_ENV").unwrap_or_else(|_| "dev".into());
    let env = EnvName::parse(&env_raw)
        .context("MH_ENV debe ser minúsculas sin símbolos (dev, staging, prod)")?;
    let cache = match std::env::var("REDIS_CACHE_URL") {
        Ok(u) if !u.trim().is_empty() => Cache::connect(env.clone(), &u)
            .await
            .context("REDIS_CACHE_URL: no se pudo conectar")?,
        _ => {
            tracing::warn!("REDIS_CACHE_URL no definida: caché del asistente apagada");
            Cache::disabled(env.clone())
        }
    };
    let broker = match std::env::var("REDIS_BROKER_URL") {
        Ok(u) if !u.trim().is_empty() => Some(
            mh_rag::queue::Broker::connect(&env, &u)
                .await
                .context("REDIS_BROKER_URL: no se pudo conectar")?,
        ),
        _ => None,
    };
    if std::env::var("REDIS_CACHE_URL")
        .ok()
        .filter(|s| !s.is_empty())
        .is_some()
        && std::env::var("REDIS_CACHE_URL").ok() == std::env::var("REDIS_BROKER_URL").ok()
    {
        anyhow::bail!("REDIS_CACHE_URL y REDIS_BROKER_URL deben ser instancias distintas");
    }
    let inline_worker = match (&broker, std::env::var("RAG_INLINE_WORKER_DATABASE_URL")) {
        (None, Ok(u)) if !u.trim().is_empty() => {
            tracing::warn!("indexación EN LÍNEA (solo desarrollo, sin Celery, sin PDF)");
            Some(mh_db::connect(&u, 2).await?)
        }
        (None, _) => {
            tracing::warn!(
                "REDIS_BROKER_URL no definida: los documentos quedan pendientes de indexar"
            );
            None
        }
        _ => None,
    };
    let embedder = Embedder::from_env();
    let provider = ChatProvider::from_env();
    if embedder.is_simulated() {
        tracing::warn!("VOYAGE_API_KEY no definida: embeddings SIMULADOS (no semánticos)");
    }
    if provider.is_simulated() {
        tracing::warn!("ANTHROPIC_API_KEY no definida: asistente en modo SIMULADO (extractivo)");
    }
    let store = mh_rag::storage::ObjectStore::from_env().map_err(anyhow::Error::msg)?;
    if store.backend() == "db" {
        tracing::warn!(
            "R2 no configurado: los originales se guardan en PostgreSQL (mh.document_blobs)"
        );
    }
    Ok(identity_api::RagState {
        assistant: Assistant {
            cache,
            embedder,
            provider,
        },
        broker,
        inline_worker,
        store,
    })
}
