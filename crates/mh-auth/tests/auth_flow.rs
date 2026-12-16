//! Inicio de sesión real: contraseña temporal → cambio → alta TOTP → sesión,
//! anti-reuso, recuperación, bloqueo y reglas de administración.

use mh_auth::flow::{self, FinishInput, Stage};
use mh_auth::users::{self, CreatedUser};
use mh_auth::{totp, AuthError, AuthKey};
use mh_core::{CompanyId, Role, UserId};
use mh_db::testing::TestDb;
use mh_db::{begin_company_tx, load_membership, resolve_session};
use sha2::{Digest, Sha256};

type R = anyhow::Result<()>;
const T0: i64 = 1_800_000_000; // instante fijo para los códigos TOTP
const GOOD_PW: &str = "lámpara verde sobre la mesa";

fn key() -> AuthKey {
    AuthKey::from_hex(&"5a".repeat(32)).expect("llave de prueba")
}

fn code(secret_b32: &str, t: i64) -> String {
    let s = data_encoding::BASE32_NOPAD
        .decode(secret_b32.as_bytes())
        .expect("base32");
    totp::code_at(&s, totp::step_at(t))
}

async fn create(
    db: &TestDb,
    c: CompanyId,
    admin: UserId,
    email: &str,
    role: Role,
) -> Result<CreatedUser, AuthError> {
    let mut tx = begin_company_tx(&db.app, c, admin).await?;
    let m = load_membership(&mut tx, admin)
        .await?
        .ok_or(AuthError::Forbidden)?;
    let out = users::create_user(&mut tx, &m, email, "Nora Prueba Ficticia", role, &[]).await?;
    tx.commit().await?;
    Ok(out)
}

/// Lleva a una cuenta nueva hasta su primera sesión. Devuelve
/// (secreto base32, token, códigos de recuperación).
async fn onboard(
    db: &TestDb,
    email: &str,
    temp: &str,
) -> anyhow::Result<(String, String, Vec<String>)> {
    let k = key();
    let s1 = flow::login(&db.app, email, temp).await?;
    assert_eq!(s1.next, Stage::ChangePassword);
    let s2 = flow::change_password(&db.app, &s1.challenge, GOOD_PW).await?;
    assert_eq!(s2.next, Stage::Enroll);
    let info = flow::enroll_start(&db.app, Some(&k), &s2.challenge).await?;
    let sess = flow::finish(
        &db.app,
        Some(&k),
        &s2.challenge,
        FinishInput::Code(code(&info.secret, T0)),
        T0,
    )
    .await?;
    let codes = sess.recovery_codes.expect("códigos al dar de alta");
    Ok((info.secret, sess.token, codes))
}

#[tokio::test]
async fn temporary_password_to_first_session_with_mfa() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let k = key();
    let out = create(&db, s.mh, s.fer, "Nora@Ejemplo.test", Role::Sales).await?;
    assert!(out.created);
    let temp = out.temporary_password.expect("temporal");

    // Correo con mayúsculas y contraseña equivocada → genérico.
    assert!(matches!(
        flow::login(&db.app, "nora@ejemplo.test", "no es la contraseña").await,
        Err(AuthError::InvalidCredentials)
    ));
    let s1 = flow::login(&db.app, "  NORA@ejemplo.test ", &temp).await?;
    assert_eq!(s1.next, Stage::ChangePassword);
    // Sin cambiar la contraseña no se puede dar de alta el MFA.
    assert!(matches!(
        flow::enroll_start(&db.app, Some(&k), &s1.challenge).await,
        Err(AuthError::ChallengeInvalid)
    ));
    assert!(matches!(
        flow::change_password(&db.app, &s1.challenge, "corta").await,
        Err(AuthError::WeakPassword("muy_corta"))
    ));
    assert!(matches!(
        flow::change_password(&db.app, &s1.challenge, &temp).await,
        Err(AuthError::WeakPassword("igual_a_la_temporal"))
    ));
    assert!(matches!(
        flow::change_password(&db.app, &s1.challenge, "nora-y-su-gato-2026").await,
        Err(AuthError::WeakPassword("contiene_tu_correo"))
    ));
    let s2 = flow::change_password(&db.app, &s1.challenge, GOOD_PW).await?;
    assert_eq!(s2.next, Stage::Enroll);

    // Sin llave de cifrado: 503, no se guarda el secreto en claro.
    assert!(matches!(
        flow::enroll_start(&db.app, None, &s2.challenge).await,
        Err(AuthError::Unavailable)
    ));
    let info = flow::enroll_start(&db.app, Some(&k), &s2.challenge).await?;
    assert!(info.otpauth_uri.contains("nora%40ejemplo.test"));
    // Un código de recuperación no sirve para confirmar el alta.
    assert!(matches!(
        flow::finish(
            &db.app,
            Some(&k),
            &s2.challenge,
            FinishInput::Recovery("AAAAA-BBBBB".into()),
            T0
        )
        .await,
        Err(AuthError::ChallengeInvalid)
    ));
    assert!(matches!(
        flow::finish(
            &db.app,
            Some(&k),
            &s2.challenge,
            FinishInput::Code("000000".into()),
            T0 + 3600
        )
        .await,
        Err(AuthError::CodeInvalid)
    ));
    let sess = flow::finish(
        &db.app,
        Some(&k),
        &s2.challenge,
        FinishInput::Code(code(&info.secret, T0)),
        T0,
    )
    .await?;
    let codes = sess.recovery_codes.clone().expect("códigos");
    assert_eq!(codes.len(), 10);
    let user = resolve_session(&db.app, &Sha256::digest(sess.token.as_bytes()))
        .await?
        .expect("sesión válida");
    // El reto ya se consumió.
    assert!(matches!(
        flow::finish(
            &db.app,
            Some(&k),
            &s2.challenge,
            FinishInput::Code(code(&info.secret, T0 + 30)),
            T0 + 30
        )
        .await,
        Err(AuthError::ChallengeInvalid)
    ));

    // La membresía otorgada es la de MH, rol ventas.
    let mut tx = begin_company_tx(&db.app, s.mh, user).await?;
    let m = load_membership(&mut tx, user)
        .await?
        .expect("miembro de MH");
    assert_eq!(m.roles, vec![Role::Sales]);
    drop(tx);
    let mut tx = begin_company_tx(&db.app, s.cfn, user).await?;
    assert!(
        load_membership(&mut tx, user).await?.is_none(),
        "nada en CFN"
    );
    drop(tx);

    // Segundo inicio: ya pide el código (no el alta) y la contraseña nueva.
    assert!(matches!(
        flow::login(&db.app, "nora@ejemplo.test", &temp).await,
        Err(AuthError::InvalidCredentials)
    ));
    let s3 = flow::login(&db.app, "nora@ejemplo.test", GOOD_PW).await?;
    assert_eq!(s3.next, Stage::Mfa);
    // Mismo código del alta (mismo paso) → rechazado por reuso.
    assert!(matches!(
        flow::finish(
            &db.app,
            Some(&k),
            &s3.challenge,
            FinishInput::Code(code(&info.secret, T0)),
            T0
        )
        .await,
        Err(AuthError::CodeInvalid)
    ));
    let again = flow::finish(
        &db.app,
        Some(&k),
        &s3.challenge,
        FinishInput::Code(code(&info.secret, T0 + 30)),
        T0 + 30,
    )
    .await?;
    assert!(
        again.recovery_codes.is_none(),
        "los códigos solo se muestran al alta"
    );

    // Código de recuperación: sirve una vez, con o sin guion.
    let s4 = flow::login(&db.app, "nora@ejemplo.test", GOOD_PW).await?;
    let rc = codes[3].to_lowercase().replace('-', " ");
    flow::finish(
        &db.app,
        Some(&k),
        &s4.challenge,
        FinishInput::Recovery(rc.clone()),
        T0 + 60,
    )
    .await?;
    let s5 = flow::login(&db.app, "nora@ejemplo.test", GOOD_PW).await?;
    assert!(matches!(
        flow::finish(
            &db.app,
            Some(&k),
            &s5.challenge,
            FinishInput::Recovery(rc),
            T0 + 60
        )
        .await,
        Err(AuthError::CodeInvalid)
    ));
    let p = users::profile(&db.app, user).await?;
    assert!(p.mfa_enrolled);
    assert_eq!(p.recovery_codes_left, 9);

    // Cerrar sesión revoca el token.
    assert!(flow::logout(&db.app, &again.token).await?);
    assert!(
        resolve_session(&db.app, &Sha256::digest(again.token.as_bytes()))
            .await?
            .is_none()
    );
    assert!(!flow::logout(&db.app, &again.token).await?);
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn lockout_after_five_failures_and_challenge_attempts() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;
    let k = key();
    let temp = create(&db, s.mh, s.fer, "omar@ejemplo.test", Role::Operations)
        .await?
        .temporary_password
        .expect("temporal");
    let (secret, _, _) = onboard(&db, "omar@ejemplo.test", &temp).await?;

    // 5 códigos malos agotan el reto y suman al contador de la cuenta.
    let c = flow::login(&db.app, "omar@ejemplo.test", GOOD_PW).await?;
    for _ in 0..5 {
        assert!(matches!(
            flow::finish(
                &db.app,
                Some(&k),
                &c.challenge,
                FinishInput::Code("123456".into()),
                T0 + 600
            )
            .await,
            Err(AuthError::CodeInvalid) | Err(AuthError::ChallengeInvalid)
        ));
    }
    assert!(
        matches!(
            flow::finish(
                &db.app,
                Some(&k),
                &c.challenge,
                FinishInput::Code(code(&secret, T0 + 600)),
                T0 + 600
            )
            .await,
            Err(AuthError::ChallengeInvalid)
        ),
        "un reto con 5 intentos fallidos ya no sirve"
    );

    // Esos 5 fallos bloquearon la cuenta: ni con la contraseña correcta.
    assert!(matches!(
        flow::login(&db.app, "omar@ejemplo.test", GOOD_PW).await,
        Err(AuthError::InvalidCredentials)
    ));
    let locked: bool = sqlx::query_scalar(
        "SELECT locked_until > now() FROM mh.user_credentials c JOIN mh.users u ON u.id = c.user_id
         WHERE u.email = 'omar@ejemplo.test'",
    )
    .fetch_one(&db.admin)
    .await?;
    assert!(locked);
    // Pasados los 15 minutos vuelve a entrar y el contador se reinicia.
    sqlx::query("UPDATE mh.user_credentials SET locked_until = now() - interval '1 second'")
        .execute(&db.admin)
        .await?;
    let c = flow::login(&db.app, "omar@ejemplo.test", GOOD_PW).await?;
    flow::finish(
        &db.app,
        Some(&k),
        &c.challenge,
        FinishInput::Code(code(&secret, T0 + 900)),
        T0 + 900,
    )
    .await?;
    let fails: i32 = sqlx::query_scalar("SELECT failed_attempts FROM mh.user_credentials c JOIN mh.users u ON u.id = c.user_id WHERE u.email = 'omar@ejemplo.test'")
        .fetch_one(&db.admin)
        .await?;
    assert_eq!(fails, 0);

    // Contraseña equivocada 5 veces también bloquea.
    for _ in 0..5 {
        assert!(
            flow::login(&db.app, "omar@ejemplo.test", "otra contraseña larga")
                .await
                .is_err()
        );
    }
    assert!(matches!(
        flow::login(&db.app, "omar@ejemplo.test", GOOD_PW).await,
        Err(AuthError::InvalidCredentials)
    ));
    // Un correo inexistente responde exactamente igual.
    assert!(matches!(
        flow::login(&db.app, "nadie@ejemplo.test", GOOD_PW).await,
        Err(AuthError::InvalidCredentials)
    ));
    // Las cuentas sembradas sin credencial (tokens de desarrollo) no entran
    // por contraseña.
    assert!(matches!(
        flow::login(&db.app, "ana@ejemplo.test", GOOD_PW).await,
        Err(AuthError::InvalidCredentials)
    ));
    // Un reto viejo deja de servir cuando se abre otro.
    sqlx::query("UPDATE mh.user_credentials SET locked_until = NULL, failed_attempts = 0")
        .execute(&db.admin)
        .await?;
    let old = flow::login(&db.app, "omar@ejemplo.test", GOOD_PW).await?;
    let new = flow::login(&db.app, "omar@ejemplo.test", GOOD_PW).await?;
    assert!(matches!(
        flow::finish(
            &db.app,
            Some(&k),
            &old.challenge,
            FinishInput::Code(code(&secret, T0 + 1200)),
            T0 + 1200
        )
        .await,
        Err(AuthError::ChallengeInvalid)
    ));
    flow::finish(
        &db.app,
        Some(&k),
        &new.challenge,
        FinishInput::Code(code(&secret, T0 + 1200)),
        T0 + 1200,
    )
    .await?;
    // Un reto vencido tampoco.
    let late = flow::login(&db.app, "omar@ejemplo.test", GOOD_PW).await?;
    sqlx::query("UPDATE mh.login_challenges SET expires_at = now() - interval '1 second'")
        .execute(&db.admin)
        .await?;
    assert!(matches!(
        flow::finish(
            &db.app,
            Some(&k),
            &late.challenge,
            FinishInput::Code(code(&secret, T0 + 1230)),
            T0 + 1230
        )
        .await,
        Err(AuthError::ChallengeInvalid)
    ));
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn admin_rules_and_company_isolation() -> R {
    let db = TestDb::new().await?;
    let s = &db.seed;

    // Solo un admin de la empresa activa da de alta.
    assert!(matches!(
        create(&db, s.mh, s.ana, "x@ejemplo.test", Role::Sales).await,
        Err(AuthError::Forbidden)
    ));
    // fer es admin de MH, no de CFN.
    assert!(matches!(
        create(&db, s.cfn, s.fer, "x@ejemplo.test", Role::Sales).await,
        Err(AuthError::Forbidden)
    ));
    assert!(matches!(
        create(&db, s.mh, s.fer, "no-es-correo", Role::Sales).await,
        Err(AuthError::Invalid(_))
    ));

    // carla (admin de CFN) agrega a ana, que ya existe por MH: solo se
    // agrega la membresía, sin contraseña temporal.
    let out = create(&db, s.cfn, s.carla, "ana@ejemplo.test", Role::Operations).await?;
    assert!(!out.created);
    assert!(out.temporary_password.is_none());
    assert_eq!(out.user_id, s.ana.0);
    let creds: i64 =
        sqlx::query_scalar("SELECT count(*) FROM mh.user_credentials WHERE user_id = $1")
            .bind(s.ana.0)
            .fetch_one(&db.admin)
            .await?;
    assert_eq!(
        creds, 0,
        "no se creó ni cambió credencial de una cuenta existente"
    );

    // La lista de miembros de CFN no muestra a quien solo está en MH.
    let mut tx = begin_company_tx(&db.app, s.cfn, s.carla).await?;
    let m = load_membership(&mut tx, s.carla).await?.expect("admin CFN");
    let list = users::members(&mut tx, &m).await?;
    drop(tx);
    let emails: Vec<&str> = list.iter().map(|m| m.email.as_str()).collect();
    assert!(emails.contains(&"ana@ejemplo.test"));
    assert!(emails.contains(&"carla@ejemplo.test"));
    assert!(
        !emails.contains(&"fer@ejemplo.test"),
        "fer solo está en MH: {emails:?}"
    );
    assert!(!emails.contains(&"beto@ejemplo.test"));

    // Un no admin no puede listar.
    let mut tx = begin_company_tx(&db.app, s.mh, s.ana).await?;
    let m = load_membership(&mut tx, s.ana).await?.expect("miembro");
    assert!(matches!(
        users::members(&mut tx, &m).await,
        Err(AuthError::Forbidden)
    ));
    drop(tx);

    // Revocar: fer quita ventas a ana en MH; no puede quitarse su admin.
    let mut tx = begin_company_tx(&db.app, s.mh, s.fer).await?;
    let m = load_membership(&mut tx, s.fer).await?.expect("admin");
    users::revoke_role(&mut tx, &m, s.ana.0, Role::Sales).await?;
    tx.commit().await?;
    let mut tx = begin_company_tx(&db.app, s.mh, s.fer).await?;
    let m = load_membership(&mut tx, s.fer).await?.expect("admin");
    assert!(matches!(
        users::revoke_role(&mut tx, &m, s.fer.0, Role::Admin).await,
        Err(AuthError::Conflict(_))
    ));
    drop(tx);
    let mut tx = begin_company_tx(&db.app, s.mh, s.ana).await?;
    assert!(
        load_membership(&mut tx, s.ana).await?.is_none(),
        "ana ya no es miembro de MH"
    );
    drop(tx);

    // Defensa en la base: ana (no admin en MJGV) no puede auto-otorgarse admin
    // aunque RLS le deje insertar en la empresa activa.
    let mut tx = begin_company_tx(&db.app, s.mjgv, s.ana).await?;
    let err = sqlx::query(
        "INSERT INTO mh.user_company_roles (company_id, user_id, role) VALUES ($1, $2, 'admin')",
    )
    .bind(s.mjgv.0)
    .bind(s.ana.0)
    .execute(&mut *tx)
    .await
    .expect_err("solo admin gestiona membresías");
    assert_eq!(
        err.as_database_error().and_then(|d| d.code()).as_deref(),
        Some("42501")
    );
    drop(tx);

    // El rol de aplicación no puede leer credenciales ni retos.
    for t in [
        "user_credentials",
        "mfa_recovery_codes",
        "login_challenges",
        "auth_events",
    ] {
        let err = sqlx::query(&format!("SELECT 1 FROM mh.{t} LIMIT 1"))
            .execute(&db.app)
            .await
            .expect_err("sin permiso");
        assert_eq!(
            err.as_database_error().and_then(|d| d.code()).as_deref(),
            Some("42501"),
            "{t}"
        );
    }
    // Ni llamar la función interna de fallos.
    let err = sqlx::query("SELECT mh.auth_register_failure($1, 'locked')")
        .bind(s.ana.0)
        .execute(&db.app)
        .await
        .expect_err("función interna");
    assert_eq!(
        err.as_database_error().and_then(|d| d.code()).as_deref(),
        Some("42501")
    );
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn first_admin_is_bootstrapped_from_the_cli_and_can_sign_in() -> R {
    let db = TestDb::new().await?;
    let out = mh_auth::bootstrap::create_admin(
        &db.admin,
        "Lia@Ejemplo.test",
        "Lía Ficticia",
        "cfn180710q42",
    )
    .await?;
    let temp = out.temporary_password.expect("temporal");
    let (_, token, _) = onboard(&db, "lia@ejemplo.test", &temp).await?;
    let user = resolve_session(&db.app, &Sha256::digest(token.as_bytes()))
        .await?
        .expect("sesión");
    let mut tx = begin_company_tx(&db.app, db.seed.cfn, user).await?;
    assert_eq!(
        load_membership(&mut tx, user)
            .await?
            .expect("miembro")
            .roles,
        vec![Role::Admin]
    );
    drop(tx);
    // Repetirlo no cambia la contraseña ni el MFA ya configurados.
    let again =
        mh_auth::bootstrap::create_admin(&db.admin, "lia@ejemplo.test", "Lía", "CFN180710Q42")
            .await?;
    assert!(again.temporary_password.is_none());
    let s = flow::login(&db.app, "lia@ejemplo.test", GOOD_PW).await?;
    assert_eq!(s.next, Stage::Mfa);
    assert!(matches!(
        mh_auth::bootstrap::create_admin(&db.admin, "x@ejemplo.test", "X", "AAA010101AAA").await,
        Err(AuthError::NotFound)
    ));
    db.drop().await;
    Ok(())
}
