//! Conectores: llaves cifradas, firma HMAC, idempotencia y aislamiento por
//! razón social decidido por la llave.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use mh_connectors::{self as cx, signature, ConnectorError, MasterKey, SignedRequest};
use mh_core::{CompanyId, UserId};
use mh_db::testing::TestDb;
use mh_db::{begin_company_tx, load_membership, Membership, Tx};
use serde_json::{json, Value};
use uuid::Uuid;

type R = anyhow::Result<()>;

const MASTER: &str = "8f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0";
const NOW: i64 = 1_800_000_000;

fn master() -> MasterKey {
    MasterKey::from_hex(MASTER).expect("llave maestra de prueba")
}

async fn ctx(db: &TestDb, c: CompanyId, u: UserId) -> anyhow::Result<(Tx, Membership)> {
    let mut tx = begin_company_tx(&db.app, c, u).await?;
    let m = load_membership(&mut tx, u).await?.expect("miembro");
    Ok((tx, m))
}

struct Key {
    id: Uuid,
    key_id: String,
    secret: Vec<u8>,
}

async fn issue(
    db: &TestDb,
    company: CompanyId,
    admin: UserId,
    source: &str,
) -> anyhow::Result<Key> {
    let (mut tx, m) = ctx(db, company, admin).await?;
    let k = cx::create_key(&mut tx, &m, Some(&master()), company, source).await?;
    tx.commit().await?;
    let raw = URL_SAFE_NO_PAD.decode(k.secret.trim_start_matches("whsec_"))?;
    Ok(Key {
        id: k.key.id,
        key_id: k.key.key_id,
        secret: raw,
    })
}

fn event(event_id: &str, event_type: &str, data: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({ "event_id": event_id, "event_type": event_type, "data": data }))
        .expect("json")
}

async fn send(db: &TestDb, k: &Key, body: &[u8]) -> Result<cx::Receipt, ConnectorError> {
    let sig = signature::sign(&k.secret, NOW, body);
    cx::receive(
        &db.app,
        Some(&master()),
        SignedRequest {
            key_id: &k.key_id,
            timestamp: &NOW.to_string(),
            signature: &sig,
            body,
        },
        NOW + 5,
    )
    .await
}

fn issued(obra: &str, qty: &str) -> Value {
    json!({ "obra_id": obra, "sku": "CEM-50", "description": "Cemento 50 kg", "unit": "saco",
            "quantity": qty, "employee_ref": "EMP-0007" })
}

async fn movements(
    db: &TestDb,
    company: CompanyId,
) -> anyhow::Result<Vec<(String, String, String, Option<Uuid>)>> {
    Ok(sqlx::query_as(
        "SELECT kind, quantity::text, unit_cost::text, budget_line_id FROM mh.stock_movements
          WHERE company_id = $1 AND source_system = 'contrataciones-mh' ORDER BY occurred_at",
    )
    .bind(company.0)
    .fetch_all(&db.admin)
    .await?)
}

#[tokio::test]
async fn contrataciones_events_are_logged_once_but_never_count_as_cost() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let k = issue(&db, s.mh, s.fer, "contrataciones-mh").await?;

    let body = event("inv-001", "inventory.issued", issued("OBRA-MH-1", "3"));
    let r = send(&db, &k, &body).await?;
    // Regla de MH: solo cuentan compras y gastos registrados en Nexus.
    assert_eq!(r.status, "ignored", "{:?}", r.error);
    assert!(movements(&db, s.mh).await?.is_empty());
    let ret = send(
        &db,
        &k,
        &event("inv-002", "inventory.returned", issued("OBRA-MH-1", "1")),
    )
    .await?;
    assert_eq!(ret.status, "ignored");
    assert!(movements(&db, s.mh).await?.is_empty());

    // Reintento del emisor: mismo resultado, sin duplicar en la bandeja.
    let again = send(&db, &k, &body).await?;
    assert_eq!(again.status, "duplicate:ignored");
    assert_eq!(again.inbox_id, r.inbox_id);
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM mh.inbox_events")
        .fetch_one(&db.admin)
        .await?;
    assert_eq!(n, 2);

    // Mismo event_id con otro contenido: conflicto.
    let other = event("inv-001", "inventory.issued", issued("OBRA-MH-1", "30"));
    assert!(matches!(
        send(&db, &k, &other).await,
        Err(ConnectorError::Conflict(_))
    ));

    // Y la base tampoco acepta movimientos de almacén con origen externo.
    let (mut tx, _) = ctx(&db, s.mh, s.dana).await?;
    let e = sqlx::query(
        "INSERT INTO mh.stock_movements (company_id, kind, project_id, description, unit, quantity, unit_cost, source_system, external_ref)
         SELECT mh.current_company_id(), 'issue', id, 'x', 'pza', 1, 1, 'contrataciones-mh', 'inv-001' FROM mh.projects LIMIT 1",
    )
    .execute(&mut *tx)
    .await;
    assert!(
        e.is_err(),
        "solo se aceptan movimientos capturados en Nexus"
    );
    tx.rollback().await?;

    // Solo se reintentan eventos fallidos.
    let (mut tx, m) = ctx(&db, s.mh, s.fer).await?;
    assert!(matches!(
        cx::retry(&mut tx, &m, r.inbox_id).await,
        Err(ConnectorError::Conflict(_))
    ));
    tx.rollback().await?;

    // La llave registra su último uso.
    let used: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT last_used_at FROM mh.connector_keys WHERE id = $1")
            .bind(k.id)
            .fetch_one(&db.admin)
            .await?;
    assert!(used.is_some());
    Ok(())
}

#[tokio::test]
async fn bad_signatures_are_rejected_uniformly() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let k = issue(&db, s.mh, s.fer, "contrataciones-mh").await?;
    let body = event("inv-x", "inventory.issued", issued("OBRA-MH-1", "1"));
    let ts = NOW.to_string();
    let good = signature::sign(&k.secret, NOW, &body);
    let call = |key_id: &str, sig: String, now: i64, body: Vec<u8>| {
        let key_id = key_id.to_string();
        let ts = ts.clone();
        let pool = db.app.clone();
        async move {
            cx::receive(
                &pool,
                Some(&master()),
                SignedRequest {
                    key_id: &key_id,
                    timestamp: &ts,
                    signature: &sig,
                    body: &body,
                },
                now,
            )
            .await
        }
    };
    // Otro secreto.
    let forged = signature::sign(b"no-es-el-secreto-de-esta-llave!!", NOW, &body);
    assert!(matches!(
        call(&k.key_id, forged, NOW, body.clone()).await,
        Err(ConnectorError::Unauthenticated)
    ));
    // Cuerpo alterado.
    let mut tampered = body.clone();
    tampered.extend_from_slice(b" ");
    assert!(matches!(
        call(&k.key_id, good.clone(), NOW, tampered).await,
        Err(ConnectorError::Unauthenticated)
    ));
    // Repetición fuera de ventana.
    assert!(matches!(
        call(&k.key_id, good.clone(), NOW + 301, body.clone()).await,
        Err(ConnectorError::Unauthenticated)
    ));
    // Llave inexistente.
    assert!(matches!(
        call(
            "ck_AAAAAAAAAAAAAAAAAAAAAAAA",
            good.clone(),
            NOW,
            body.clone()
        )
        .await,
        Err(ConnectorError::Unauthenticated)
    ));
    // Sin llave maestra el servicio no acepta nada.
    let r = cx::receive(
        &db.app,
        None,
        SignedRequest {
            key_id: &k.key_id,
            timestamp: &ts,
            signature: &good,
            body: &body,
        },
        NOW,
    )
    .await;
    assert!(matches!(r, Err(ConnectorError::Unavailable)));
    // Revocada: deja de funcionar de inmediato.
    let (mut tx, m) = ctx(&db, s.mh, s.fer).await?;
    cx::revoke_key(&mut tx, &m, k.id).await?;
    tx.commit().await?;
    assert!(matches!(
        call(&k.key_id, good, NOW, body).await,
        Err(ConnectorError::Unauthenticated)
    ));
    // Nada llegó a la bandeja.
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM mh.inbox_events")
        .fetch_one(&db.admin)
        .await?;
    assert_eq!(n, 0);
    Ok(())
}

#[tokio::test]
async fn the_key_decides_the_company_not_the_body() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let k = issue(&db, s.mh, s.fer, "contrataciones-mh").await?;
    // Aunque mencione una obra de MJGV, el evento queda en la bandeja de MH.
    let r = send(
        &db,
        &k,
        &event("inv-1", "inventory.issued", issued("OBRA-MJGV-1", "1")),
    )
    .await?;
    assert_eq!(r.status, "ignored");
    // Un campo company_id en el sobre se rechaza (sobre estricto).
    let body = serde_json::to_vec(&json!({ "event_id": "x", "event_type": "inventory.issued",
        "company_id": s.mjgv.0, "data": issued("OBRA-MJGV-1", "1") }))?;
    assert!(matches!(
        send(&db, &k, &body).await,
        Err(ConnectorError::Invalid(_))
    ));
    let rows: Vec<Uuid> = sqlx::query_scalar("SELECT DISTINCT company_id FROM mh.inbox_events")
        .fetch_all(&db.admin)
        .await?;
    assert_eq!(rows, vec![s.mh.0]);
    // El admin de MJGV no ve nada en su bandeja.
    let (mut tx, m) = ctx(&db, s.mh, s.fer).await?;
    assert_eq!(cx::list_inbox(&mut tx, &m, None).await?.len(), 1);
    tx.rollback().await?;
    let (mut tx, m) = ctx(&db, s.cfn, s.carla).await?;
    assert!(cx::list_inbox(&mut tx, &m, None).await?.is_empty());
    tx.rollback().await?;
    Ok(())
}

#[tokio::test]
async fn only_admins_manage_keys_and_secrets_are_encrypted() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    assert!(matches!(
        cx::create_key(&mut tx, &m, Some(&master()), s.mh, "checador").await,
        Err(ConnectorError::Forbidden)
    ));
    assert!(matches!(
        cx::list_keys(&mut tx, &m).await,
        Err(ConnectorError::Forbidden)
    ));
    tx.rollback().await?;

    let k = issue(&db, s.mh, s.fer, "checador").await?;
    // Una sola llave vigente por sistema: rotar = revocar y crear otra.
    let (mut tx, m) = ctx(&db, s.mh, s.fer).await?;
    assert!(matches!(
        cx::create_key(&mut tx, &m, Some(&master()), s.mh, "checador").await,
        Err(ConnectorError::Conflict(_))
    ));
    tx.rollback().await?;
    let (mut tx, m) = ctx(&db, s.mh, s.fer).await?;
    assert!(matches!(
        cx::create_key(&mut tx, &m, Some(&master()), s.mh, "odoo").await,
        Err(ConnectorError::Invalid(_))
    ));
    assert!(matches!(
        cx::create_key(&mut tx, &m, None, s.mh, "checador").await,
        Err(ConnectorError::Unavailable)
    ));
    tx.rollback().await?;

    // El secreto no está en claro en la base.
    let ct: Vec<u8> =
        sqlx::query_scalar("SELECT secret_ciphertext FROM mh.connector_keys WHERE id = $1")
            .bind(k.id)
            .fetch_one(&db.admin)
            .await?;
    assert!(!ct.windows(k.secret.len()).any(|w| w == k.secret.as_slice()));

    // El secreto cifrado tampoco se puede reescribir.
    let (mut tx, _) = ctx(&db, s.mh, s.fer).await?;
    let e = sqlx::query(
        "UPDATE mh.connector_keys SET secret_ciphertext = secret_ciphertext WHERE id = $1",
    )
    .bind(k.id)
    .execute(&mut *tx)
    .await;
    assert!(e.is_err(), "la app no tiene UPDATE sobre el secreto");
    tx.rollback().await?;

    // El directorio de enrutamiento no es accesible para la app.
    assert!(sqlx::query("SELECT * FROM mh.connector_key_directory")
        .fetch_all(&db.app)
        .await
        .is_err());

    // El admin de CFN no ve las llaves de MH.
    let (mut tx, m) = ctx(&db, s.cfn, s.carla).await?;
    assert!(cx::list_keys(&mut tx, &m).await?.is_empty());
    tx.rollback().await?;

    // Un sistema sin manejador todavía: se guarda como ignorado.
    let r = send(
        &db,
        &k,
        &event("chk-1", "attendance.checked_in", json!({ "x": 1 })),
    )
    .await?;
    assert_eq!(r.status, "ignored");
    Ok(())
}

#[tokio::test]
async fn approving_a_purchase_order_writes_the_outbox() -> R {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (project, supplier): (Uuid, Uuid) = sqlx::query_as(
        "SELECT p.id, (SELECT id FROM mh.parties WHERE company_id = p.company_id AND is_supplier)
           FROM mh.projects p WHERE p.company_id = $1",
    )
    .bind(s.mh.0)
    .fetch_one(&db.admin)
    .await?;
    let (mut tx, m) = ctx(&db, s.mh, s.dana).await?;
    let po = mh_sales::purchases::requisition_from_shortages(
        &mut tx,
        &m,
        project,
        mh_sales::purchases::FromShortages {
            supplier_id: supplier,
            budget_line_ids: vec![],
        },
    )
    .await?;
    tx.commit().await?;
    let (mut tx, m) = ctx(&db, s.mh, s.eli).await?;
    mh_sales::purchases::po_action(
        &mut tx,
        &m,
        po.summary.id,
        mh_sales::purchases::PoAction::Approve,
        po.summary.row_version,
    )
    .await?;
    tx.commit().await?;

    let (mut tx, m) = ctx(&db, s.mh, s.fer).await?;
    let out = cx::list_outbox(&mut tx, &m).await?;
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].topic, "purchase_order.approved");
    assert_eq!(out[0].payload["folio"], "P00001");
    tx.rollback().await?;
    // CFN no ve el evento de MH.
    let (mut tx, m) = ctx(&db, s.cfn, s.carla).await?;
    assert!(cx::list_outbox(&mut tx, &m).await?.is_empty());
    tx.rollback().await?;
    Ok(())
}
