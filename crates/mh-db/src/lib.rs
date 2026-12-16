//! Acceso a PostgreSQL con contexto de razón social obligatorio.
//!
//! La única forma de obtener una transacción para datos operativos es
//! [`begin_company_tx`], que fija `app.current_company_id` y
//! `app.current_user_id` con alcance de transacción (`set_config(..., true)`,
//! equivalente a `SET LOCAL`). Al terminar la transacción el contexto
//! desaparece, así que una conexión devuelta al pool nunca "recuerda" la
//! empresa anterior.

use mh_core::{CompanyId, Permission, Role, UserId};
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{Postgres, Transaction};
use std::str::FromStr;

#[cfg(feature = "test-harness")]
pub mod testing;

pub type Tx = Transaction<'static, Postgres>;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    #[error(transparent)]
    Migrate(#[from] sqlx::migrate::MigrateError),
}

pub async fn connect(url: &str, max_connections: u32) -> Result<PgPool, DbError> {
    Ok(PgPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(std::time::Duration::from_secs(5))
        .connect(url)
        .await?)
}

/// Aplica migraciones. Debe correr con un rol administrativo, nunca con el
/// rol de aplicación.
pub async fn migrate(admin_pool: &PgPool) -> Result<(), DbError> {
    MIGRATOR.run(admin_pool).await?;
    Ok(())
}

/// Abre una transacción ligada a una razón social y a un usuario.
pub async fn begin_company_tx(
    pool: &PgPool,
    company: CompanyId,
    user: UserId,
) -> Result<Tx, DbError> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "SELECT set_config('app.current_company_id', $1, true), \
                set_config('app.current_user_id', $2, true)",
    )
    .bind(company.to_string())
    .bind(user.to_string())
    .execute(&mut *tx)
    .await?;
    Ok(tx)
}

/// Transacción de sistema (webhook ya verificado): empresa fijada por la
/// llave del conector, sin usuario. RLS sigue limitando a esa empresa.
pub async fn begin_system_tx(pool: &PgPool, company: CompanyId) -> Result<Tx, DbError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.current_company_id', $1, true)")
        .bind(company.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// Transacción sin empresa activa: solo permite ver identidad propia,
/// membresías propias y las razones sociales donde el usuario es miembro.
pub async fn begin_user_tx(pool: &PgPool, user: UserId) -> Result<Tx, DbError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT set_config('app.current_user_id', $1, true)")
        .bind(user.to_string())
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// Resuelve el hash SHA-256 de un token opaco a un usuario activo.
pub async fn resolve_session(pool: &PgPool, token_hash: &[u8]) -> Result<Option<UserId>, DbError> {
    let id: Option<uuid::Uuid> = sqlx::query_scalar("SELECT mh.resolve_session($1)")
        .bind(token_hash)
        .fetch_one(pool)
        .await?;
    Ok(id.map(UserId))
}

/// Membresía vigente de un usuario en la empresa activa de `tx`.
#[derive(Debug, Clone, Default)]
pub struct Membership {
    pub roles: Vec<Role>,
    pub permissions: Vec<Permission>,
}

impl Membership {
    pub fn has(&self, p: Permission) -> bool {
        self.permissions.contains(&p)
    }

    /// `true` si tiene alguno de los roles (admin cuenta como todos).
    pub fn has_any_role(&self, roles: &[Role]) -> bool {
        self.roles.contains(&Role::Admin) || self.roles.iter().any(|r| roles.contains(r))
    }
}

/// Carga la membresía vigente. `None` = el usuario no pertenece a la
/// empresa activa (o fue revocado): el llamador debe responder 403.
pub async fn load_membership(tx: &mut Tx, user: UserId) -> Result<Option<Membership>, DbError> {
    let rows: Vec<(String, Vec<String>)> = sqlx::query_as(
        "SELECT role, permissions FROM mh.user_company_roles \
         WHERE company_id = mh.current_company_id() AND user_id = $1 AND revoked_at IS NULL",
    )
    .bind(user.0)
    .fetch_all(&mut **tx)
    .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    let mut m = Membership::default();
    for (role, perms) in rows {
        if let Ok(r) = Role::from_str(&role) {
            m.roles.push(r);
        }
        for p in perms {
            if let Ok(p) = Permission::from_str(&p) {
                if !m.permissions.contains(&p) {
                    m.permissions.push(p);
                }
            }
        }
    }
    Ok(Some(m))
}
