//! Primer administrador de una razón social. Sin él nadie podría dar de
//! alta usuarios (el alta exige un admin con sesión). Se ejecuta desde la
//! línea de comandos con el rol de MIGRACIONES, nunca desde la API:
//!
//!   identity-api create-admin <correo> "<nombre>" <RFC de la empresa>

use sqlx::PgPool;
use uuid::Uuid;

use crate::{password, tokens, AuthError};

pub struct Bootstrapped {
    pub user_id: Uuid,
    /// `None` si la cuenta ya tenía contraseña: no se toca.
    pub temporary_password: Option<String>,
}

pub async fn create_admin(
    admin_pool: &PgPool,
    email: &str,
    display_name: &str,
    company_rfc: &str,
) -> Result<Bootstrapped, AuthError> {
    let email = email.trim().to_lowercase();
    if !email.contains('@') || email.len() > 254 {
        return Err(AuthError::Invalid("correo inválido".into()));
    }
    let mut tx = admin_pool.begin().await?;
    let company: Uuid = sqlx::query_scalar("SELECT id FROM mh.companies WHERE rfc = $1")
        .bind(company_rfc.trim().to_uppercase())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(AuthError::NotFound)?;
    let user: Uuid = sqlx::query_scalar(
        "INSERT INTO mh.users (email, display_name) VALUES ($1, $2)
         ON CONFLICT (email) DO UPDATE SET email = EXCLUDED.email
         RETURNING id",
    )
    .bind(&email)
    .bind(display_name.trim())
    .fetch_one(&mut *tx)
    .await?;
    let has_credential: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM mh.user_credentials WHERE user_id = $1)")
            .bind(user)
            .fetch_one(&mut *tx)
            .await?;
    let temporary_password = if has_credential {
        None
    } else {
        let temp = tokens::temporary_password();
        let phc = password::hash(temp.clone()).await?;
        sqlx::query(
            "INSERT INTO mh.user_credentials (user_id, password_hash, must_change_password)
             VALUES ($1, $2, true)",
        )
        .bind(user)
        .bind(&phc)
        .execute(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO mh.auth_events (user_id, event) VALUES ($1, 'user_created')")
            .bind(user)
            .execute(&mut *tx)
            .await?;
        Some(temp)
    };
    sqlx::query(
        "INSERT INTO mh.user_company_roles (company_id, user_id, role)
         VALUES ($1, $2, 'admin')
         ON CONFLICT (company_id, user_id, role) DO UPDATE SET revoked_at = NULL",
    )
    .bind(company)
    .bind(user)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Bootstrapped {
        user_id: user,
        temporary_password,
    })
}
