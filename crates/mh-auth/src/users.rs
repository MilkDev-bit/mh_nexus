//! Perfil propio y administración de usuarios de la razón social activa.

use mh_core::{Permission, Role, UserId};
use mh_db::{Membership, Tx};
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{password, tokens, AuthError};

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Profile {
    pub user_id: Uuid,
    pub email: String,
    pub display_name: String,
    pub mfa_enrolled: bool,
    #[sqlx(skip)]
    pub recovery_codes_left: i32,
}

pub async fn profile(pool: &PgPool, user: UserId) -> Result<Profile, AuthError> {
    let mut tx = mh_db::begin_user_tx(pool, user).await?;
    let mut p: Profile =
        sqlx::query_as("SELECT user_id, email, display_name, mfa_enrolled FROM mh.my_profile()")
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(AuthError::NotFound)?;
    p.recovery_codes_left = sqlx::query_scalar("SELECT mh.auth_remaining_recovery_codes()")
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(p)
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Member {
    pub user_id: Uuid,
    pub email: String,
    pub display_name: String,
    pub active: bool,
    pub mfa_enrolled: bool,
    pub must_change_password: bool,
    pub locked: bool,
    pub roles: Option<Vec<String>>,
    pub permissions: Option<Vec<String>>,
}

fn require_admin(m: &Membership) -> Result<(), AuthError> {
    // Admin explícito: `has_any_role` trata admin como comodín, aquí se
    // exige el rol en sí.
    if m.roles.contains(&Role::Admin) {
        Ok(())
    } else {
        Err(AuthError::Forbidden)
    }
}

pub async fn members(tx: &mut Tx, m: &Membership) -> Result<Vec<Member>, AuthError> {
    require_admin(m)?;
    Ok(sqlx::query_as(
        "SELECT user_id, email, display_name, active, mfa_enrolled, must_change_password,
                locked, roles, permissions
         FROM mh.company_members()",
    )
    .fetch_all(&mut **tx)
    .await?)
}

#[derive(Debug, Serialize)]
pub struct CreatedUser {
    pub user_id: Uuid,
    /// false: la cuenta ya existía (otra razón social); solo se agregó la
    /// membresía y su contraseña/MFA no se tocaron.
    pub created: bool,
    /// Se muestra UNA vez; la persona la cambia en su primer inicio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temporary_password: Option<String>,
}

fn role_str(r: Role) -> &'static str {
    match r {
        Role::Operations => "operations",
        Role::Hr => "hr",
        Role::Sales => "sales",
        Role::Billing => "billing",
        Role::Purchasing => "purchasing",
        Role::Payments => "payments",
        Role::Accounting => "accounting",
        Role::Admin => "admin",
    }
}

fn perm_str(p: Permission) -> &'static str {
    match p {
        Permission::ViewProfitability => "CAN_VIEW_PROFITABILITY",
        Permission::ViewGroupConsolidation => "CAN_VIEW_GROUP_CONSOLIDATION",
        Permission::ManageCsd => "CAN_MANAGE_CSD",
        Permission::AuthorizePayments => "CAN_AUTHORIZE_PAYMENTS",
    }
}

pub async fn create_user(
    tx: &mut Tx,
    m: &Membership,
    email: &str,
    display_name: &str,
    role: Role,
    permissions: &[Permission],
) -> Result<CreatedUser, AuthError> {
    require_admin(m)?;
    let temp = tokens::temporary_password();
    let phc = password::hash(temp.clone()).await?;
    let (user_id, created): (Uuid, bool) =
        sqlx::query_as("SELECT user_id, created FROM mh.admin_create_user($1, $2, $3)")
            .bind(email)
            .bind(display_name)
            .bind(&phc)
            .fetch_one(&mut **tx)
            .await?;
    let perms: Vec<&str> = permissions.iter().map(|p| perm_str(*p)).collect();
    sqlx::query(
        "INSERT INTO mh.user_company_roles (company_id, user_id, role, permissions)
         VALUES (mh.current_company_id(), $1, $2, $3)
         ON CONFLICT (company_id, user_id, role)
         DO UPDATE SET revoked_at = NULL, permissions = EXCLUDED.permissions",
    )
    .bind(user_id)
    .bind(role_str(role))
    .bind(&perms)
    .execute(&mut **tx)
    .await?;
    Ok(CreatedUser {
        user_id,
        created,
        temporary_password: created.then_some(temp),
    })
}

pub async fn revoke_role(
    tx: &mut Tx,
    m: &Membership,
    user: Uuid,
    role: Role,
) -> Result<(), AuthError> {
    require_admin(m)?;
    let n = sqlx::query(
        "UPDATE mh.user_company_roles SET revoked_at = now()
         WHERE company_id = mh.current_company_id() AND user_id = $1 AND role = $2
           AND revoked_at IS NULL",
    )
    .bind(user)
    .bind(role_str(role))
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AuthError::NotFound);
    }
    Ok(())
}
