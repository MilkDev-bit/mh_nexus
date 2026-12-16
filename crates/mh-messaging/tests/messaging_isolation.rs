//! Mensajería: solo integrantes leen/escriben; nada cruza de razón social;
//! la obra limita quién entra a su chat; los mensajes solo los retira su autor.

use mh_core::{CompanyId, UserId};
use mh_db::testing::TestDb;
use mh_db::{begin_company_tx, Tx};
use mh_messaging::hub::EventKind;
use mh_messaging::store::{self, NewGroup, NewMessage};
use mh_messaging::MessagingError;
use uuid::Uuid;

async fn tx(db: &TestDb, c: CompanyId, u: UserId) -> Tx {
    begin_company_tx(&db.app, c, u).await.expect("tx")
}

fn msg(body: &str) -> NewMessage {
    NewMessage {
        body: body.into(),
        client_id: Uuid::new_v4(),
    }
}

#[tokio::test]
async fn only_members_see_a_conversation_and_nothing_crosses_companies() -> anyhow::Result<()> {
    let db = TestDb::new().await?;
    let s = db.seed.clone();

    // ana crea un grupo en MH con beto.
    let mut t = tx(&db, s.mh, s.ana).await;
    let g = store::create_group(
        &mut t,
        s.mh,
        s.ana,
        NewGroup {
            title: "Cuadrilla norte".into(),
            members: vec![s.beto.0],
        },
    )
    .await?;
    let (m, ev) = store::send(&mut t, s.mh, s.ana, g, msg("Mañana colamos la losa")).await?;
    t.commit().await?;
    assert_eq!(ev.kind, EventKind::Message);
    assert_eq!(ev.company_id, s.mh.0);
    let mut users = ev.users.clone();
    users.sort();
    let mut expected = vec![s.ana.0, s.beto.0];
    expected.sort();
    assert_eq!(users, expected, "el aviso va solo a los integrantes");

    // beto lo ve y tiene 1 sin leer.
    let mut t = tx(&db, s.mh, s.beto).await;
    let list = store::list(&mut t, s.beto).await?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].unread, 1);
    assert_eq!(store::messages(&mut t, g, None).await?[0].body, m.body);
    store::mark_read(&mut t, s.beto, g).await?;
    assert_eq!(store::list(&mut t, s.beto).await?[0].unread, 0);
    t.commit().await?;

    // dana (MH, no integrante): ni lista ni mensajes ni puede escribir.
    let mut t = tx(&db, s.mh, s.dana).await;
    assert!(store::list(&mut t, s.dana).await?.is_empty());
    assert!(matches!(
        store::messages(&mut t, g, None).await,
        Err(MessagingError::NotFound)
    ));
    assert!(matches!(
        store::send(&mut t, s.mh, s.dana, g, msg("hola")).await,
        Err(MessagingError::NotFound)
    ));
    // Escritura directa a la tabla: RLS la rechaza.
    let r = sqlx::query(
        "INSERT INTO mh.messages (company_id, conversation_id, author_id, body, client_id) \
         VALUES ($1, $2, $3, 'x', gen_random_uuid())",
    )
    .bind(s.mh.0)
    .bind(g)
    .bind(s.dana.0)
    .execute(&mut *t)
    .await;
    assert!(r.is_err(), "RLS debe impedir escribir sin ser integrante");
    drop(t);

    // ana en MJGV: la conversación de MH no existe ahí.
    let mut t = tx(&db, s.mjgv, s.ana).await;
    assert!(store::list(&mut t, s.ana).await?.is_empty());
    assert!(matches!(
        store::messages(&mut t, g, None).await,
        Err(MessagingError::NotFound)
    ));
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM mh.messages")
        .fetch_one(&mut *t)
        .await?;
    assert_eq!(n, 0);
    drop(t);

    // No se puede agregar a alguien de otra empresa (carla tiene MH revocado).
    let mut t = tx(&db, s.mh, s.ana).await;
    assert!(matches!(
        store::add_members(&mut t, s.mh, g, &[s.carla.0]).await,
        Err(MessagingError::Invalid(_))
    ));
    drop(t);

    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn direct_project_and_retraction_rules() -> anyhow::Result<()> {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (obra,): (Uuid,) = sqlx::query_as("SELECT id FROM mh.projects WHERE company_id = $1")
        .bind(s.mh.0)
        .fetch_one(&db.admin)
        .await?;

    // Directa: abrirla dos veces (desde cualquiera de los dos) da la misma.
    let mut t = tx(&db, s.mh, s.ana).await;
    let d1 = store::open_direct(&mut t, s.mh, s.ana, s.beto.0).await?;
    t.commit().await?;
    let mut t = tx(&db, s.mh, s.beto).await;
    let d2 = store::open_direct(&mut t, s.mh, s.beto, s.ana.0).await?;
    assert_eq!(d1, d2);
    let list = store::list(&mut t, s.beto).await?;
    assert_eq!(
        list[0].title, "ana@ejemplo.test",
        "en directas el título es la otra persona"
    );
    // A una directa no se agrega a un tercero.
    assert!(matches!(
        store::add_members(&mut t, s.mh, d1, &[s.dana.0]).await,
        Err(MessagingError::Invalid(_))
    ));
    drop(t);

    // Idempotencia: mismo client_id = mismo mensaje.
    let mut t = tx(&db, s.mh, s.ana).await;
    let n = msg("¿ya llegó el cemento?");
    let again = NewMessage {
        body: n.body.clone(),
        client_id: n.client_id,
    };
    let (a, _) = store::send(&mut t, s.mh, s.ana, d1, n).await?;
    let (b, _) = store::send(&mut t, s.mh, s.ana, d1, again).await?;
    assert_eq!(a.id, b.id);
    t.commit().await?;

    // Solo el autor retira; el texto desaparece y queda constancia.
    let mut t = tx(&db, s.mh, s.beto).await;
    assert!(matches!(
        store::retract(&mut t, s.mh, s.beto, a.id).await,
        Err(MessagingError::Forbidden)
    ));
    drop(t);
    let mut t = tx(&db, s.mh, s.ana).await;
    let (r, ev) = store::retract(&mut t, s.mh, s.ana, a.id).await?;
    assert!(r.retracted);
    assert_eq!(r.body, "(mensaje retirado)");
    assert_eq!(ev.kind, EventKind::Retracted);
    // El texto no se puede reescribir por SQL directo.
    let e = sqlx::query("UPDATE mh.messages SET body = 'otro' WHERE id = $1")
        .bind(a.id)
        .execute(&mut *t)
        .await;
    assert!(e.is_err());
    drop(t);
    let mut t = tx(&db, s.mh, s.ana).await;
    store::retract(&mut t, s.mh, s.ana, a.id).await?;
    let (audits,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM mh.audit_log WHERE action = 'message.retracted' AND entity_id = $1",
    )
    .bind(a.id)
    .fetch_one(&mut *t)
    .await?;
    assert_eq!(audits, 1);
    t.commit().await?;

    // Chat de obra: beto no es integrante de la obra → no entra.
    let mut t = tx(&db, s.mh, s.beto).await;
    assert!(matches!(
        store::open_project(&mut t, s.mh, s.beto, obra).await,
        Err(MessagingError::Forbidden)
    ));
    drop(t);
    // fer (admin) asigna a beto a la obra y abre el chat: beto queda dentro.
    let mut t = tx(&db, s.mh, s.fer).await;
    sqlx::query(
        "INSERT INTO mh.project_members (company_id, project_id, user_id) VALUES ($1,$2,$3)",
    )
    .bind(s.mh.0)
    .bind(obra)
    .bind(s.beto.0)
    .execute(&mut *t)
    .await?;
    let pc = store::open_project(&mut t, s.mh, s.fer, obra).await?;
    let members = store::members(&mut t, pc).await?;
    assert!(members.iter().any(|p| p.user_id == s.beto.0));
    // dana no es de la obra: no se le puede agregar.
    assert!(matches!(
        store::add_members(&mut t, s.mh, pc, &[s.dana.0]).await,
        Err(MessagingError::Invalid(_))
    ));
    drop(t);
    let mut t = tx(&db, s.mh, s.fer).await;
    sqlx::query(
        "INSERT INTO mh.project_members (company_id, project_id, user_id) VALUES ($1,$2,$3)",
    )
    .bind(s.mh.0)
    .bind(obra)
    .bind(s.beto.0)
    .execute(&mut *t)
    .await?;
    let pc = store::open_project(&mut t, s.mh, s.fer, obra).await?;
    t.commit().await?;
    // Reabrir desde beto da el mismo chat.
    let mut t = tx(&db, s.mh, s.beto).await;
    assert_eq!(store::open_project(&mut t, s.mh, s.beto, obra).await?, pc);
    // beto sale; un integrante normal no saca a otros.
    assert!(matches!(
        store::remove_member(&mut t, pc, s.fer.0).await,
        Err(MessagingError::Forbidden)
    ));
    drop(t);

    db.drop().await;
    Ok(())
}
