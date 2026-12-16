//! Contabilidad: partida doble, periodos, inmutabilidad, reversión,
//! acceso solo de Contabilidad/admin, aislamiento por empresa y conciliación.

use chrono::NaiveDate;
use mh_accounting::banks::{self, FromLine, NewBankAccount};
use mh_accounting::chart;
use mh_accounting::entries::{self, EntryInput, LineInput};
use mh_accounting::{periods, reports, AccountingError};
use mh_core::{CompanyId, UserId};
use mh_db::testing::TestDb;
use mh_db::{begin_company_tx, load_membership, Membership, Tx};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use std::collections::HashMap;
use uuid::Uuid;

async fn ctx(db: &TestDb, c: CompanyId, u: UserId) -> (Tx, Membership) {
    let mut tx = begin_company_tx(&db.app, c, u).await.expect("tx");
    let m = load_membership(&mut tx, u)
        .await
        .expect("m")
        .expect("miembro");
    (tx, m)
}

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).expect("fecha")
}

fn line(account: Uuid, debit: Decimal, credit: Decimal) -> LineInput {
    LineInput {
        account_id: account,
        debit,
        credit,
        description: None,
        project_id: None,
    }
}

async fn codes(tx: &mut Tx, m: &Membership) -> HashMap<String, Uuid> {
    chart::list(tx, m)
        .await
        .expect("catálogo")
        .into_iter()
        .map(|a| (a.code, a.id))
        .collect()
}

#[tokio::test]
async fn double_entry_periods_and_reversal() -> anyhow::Result<()> {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    assert_eq!(
        chart::load_base(&mut tx, s.mh, &m).await?,
        chart::BASE_CHART.len()
    );
    assert!(matches!(
        chart::load_base(&mut tx, s.mh, &m).await,
        Err(AccountingError::Conflict(_))
    ));
    tx.commit().await?;
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    let a = codes(&mut tx, &m).await;
    let (bank, clients, sales, vat) = (a["102-01"], a["105-01"], a["401-01"], a["209-01"]);

    // Cuenta de acumulación no acepta movimientos.
    let r = entries::create(
        &mut tx,
        s.mh,
        &m,
        EntryInput {
            kind: "diario".into(),
            entry_date: d(2026, 11, 3),
            concept: "x".into(),
            lines: vec![
                line(a["100"], dec!(1), dec!(0)),
                line(bank, dec!(0), dec!(1)),
            ],
        },
    )
    .await;
    assert!(matches!(r, Err(AccountingError::Invalid(_))), "{r:?}");
    drop(tx);

    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    // Venta: cliente 1160 = ventas 1000 + IVA 160. Primero descuadrada.
    let e = entries::create(
        &mut tx,
        s.mh,
        &m,
        EntryInput {
            kind: "diario".into(),
            entry_date: d(2026, 11, 3),
            concept: "Factura A-1".into(),
            lines: vec![
                line(clients, dec!(1160.00), dec!(0)),
                line(sales, dec!(0), dec!(1000.00)),
                line(vat, dec!(0), dec!(150.00)),
            ],
        },
    )
    .await?;
    let v = e.summary.row_version;
    tx.commit().await?;
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    assert!(matches!(
        entries::post(&mut tx, &m, e.summary.id, v).await,
        Err(AccountingError::Invalid(msg)) if msg.contains("no cuadra")
    ));
    drop(tx);
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    let e = entries::update_draft(
        &mut tx,
        s.mh,
        &m,
        e.summary.id,
        v,
        EntryInput {
            kind: "diario".into(),
            entry_date: d(2026, 11, 3),
            concept: "Factura A-1".into(),
            lines: vec![
                line(clients, dec!(1160.00), dec!(0)),
                line(sales, dec!(0), dec!(1000.00)),
                line(vat, dec!(0), dec!(160.00)),
            ],
        },
    )
    .await?;
    let posted = entries::post(&mut tx, &m, e.summary.id, e.summary.row_version).await?;
    assert_eq!(posted.summary.status, "posted");
    assert_eq!(posted.summary.folio, Some(1));
    assert_eq!(posted.summary.total, dec!(1160.00));

    tx.commit().await?;
    // Contabilizada: ni renglones ni borrado por SQL directo.
    let (mut tx, _) = ctx(&db, s.mh, s.hugo).await;
    let r = sqlx::query("DELETE FROM mh.journal_lines WHERE entry_id = $1")
        .bind(e.summary.id)
        .execute(&mut *tx)
        .await;
    assert!(r.is_err());
    drop(tx);
    let (mut tx, _) = ctx(&db, s.mh, s.hugo).await;
    let r = sqlx::query("DELETE FROM mh.journal_entries WHERE id = $1")
        .bind(e.summary.id)
        .execute(&mut *tx)
        .await;
    assert!(r.is_err());
    drop(tx);

    // Cierre de noviembre: ya no se crean pólizas en el periodo; reabrir solo admin.
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    periods::set_status(&mut tx, s.mh, &m, 2026, 11, false).await?;
    tx.commit().await?;
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    let r = entries::create(
        &mut tx,
        s.mh,
        &m,
        EntryInput {
            kind: "diario".into(),
            entry_date: d(2026, 11, 30),
            concept: "tarde".into(),
            lines: vec![line(bank, dec!(1), dec!(0)), line(sales, dec!(0), dec!(1))],
        },
    )
    .await;
    assert!(matches!(r, Err(AccountingError::Conflict(msg)) if msg.contains("cerrado")));
    drop(tx);
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    assert!(matches!(
        periods::set_status(&mut tx, s.mh, &m, 2026, 11, true).await,
        Err(AccountingError::Forbidden)
    ));
    drop(tx);

    // Reversión en diciembre (abierto): saldos de noviembre intactos.
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    let rev = entries::reverse(
        &mut tx,
        s.mh,
        &m,
        s.hugo,
        e.summary.id,
        d(2026, 12, 1),
        "error de cliente",
    )
    .await?;
    assert_eq!(rev.summary.reversal_of, Some(e.summary.id));
    assert_eq!(rev.lines[0].credit, dec!(1160.00));
    assert!(matches!(
        entries::reverse(
            &mut tx,
            s.mh,
            &m,
            s.hugo,
            e.summary.id,
            d(2026, 12, 1),
            "otra vez"
        )
        .await,
        Err(AccountingError::Conflict(_))
    ));
    let nov = reports::trial_balance(&mut tx, &m, 2026, 11).await?;
    assert!(nov.balanced);
    assert_eq!(nov.total_debits, dec!(1160.00));
    let dec_ = reports::trial_balance(&mut tx, &m, 2026, 12).await?;
    assert!(dec_.balanced);
    let cl = dec_
        .rows
        .iter()
        .find(|r| r.code == "105-01")
        .expect("clientes");
    assert_eq!((cl.opening, cl.closing), (dec!(1160.00), dec!(0.00)));
    let sa = dec_
        .rows
        .iter()
        .find(|r| r.code == "401-01")
        .expect("ventas");
    assert_eq!(sa.opening, dec!(1000.00), "acreedora: saldo positivo");
    tx.commit().await?;

    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn only_accounting_or_admin_and_never_across_companies() -> anyhow::Result<()> {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    chart::load_base(&mut tx, s.mh, &m).await?;
    tx.commit().await?;

    // gil (facturación) no entra ni por el caso de uso ni por SQL directo.
    let (mut tx, m) = ctx(&db, s.mh, s.gil).await;
    assert!(matches!(
        chart::list(&mut tx, &m).await,
        Err(AccountingError::Forbidden)
    ));
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM mh.accounts")
        .fetch_one(&mut *tx)
        .await?;
    assert_eq!(n, 0, "RLS oculta el catálogo a quien no es de Contabilidad");
    drop(tx);
    // fer (admin) sí.
    let (mut tx, m) = ctx(&db, s.mh, s.fer).await;
    assert_eq!(
        chart::list(&mut tx, &m).await?.len(),
        chart::BASE_CHART.len()
    );
    drop(tx);
    // ana en MJGV (operaciones): nada; y la tabla de MJGV está vacía.
    let (mut tx, m) = ctx(&db, s.mjgv, s.ana).await;
    assert!(chart::list(&mut tx, &m).await.is_err());
    drop(tx);
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM mh.accounts WHERE company_id = $1")
        .bind(s.mjgv.0)
        .fetch_one(&db.admin)
        .await?;
    assert_eq!(n, 0);
    db.drop().await;
    Ok(())
}

#[tokio::test]
async fn bank_import_is_idempotent_and_reconciliation_checks_amount_and_account(
) -> anyhow::Result<()> {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    chart::load_base(&mut tx, s.mh, &m).await?;
    let a = codes(&mut tx, &m).await;
    // La cuenta contable del banco debe ser de bancos.
    assert!(matches!(
        banks::create_account(
            &mut tx,
            s.mh,
            &m,
            NewBankAccount {
                name: "x".into(),
                bank_name: "Banco".into(),
                account_last4: "1234".into(),
                ledger_account_id: a["401-01"],
            }
        )
        .await,
        Err(AccountingError::Invalid(_))
    ));
    let bank = banks::create_account(
        &mut tx,
        s.mh,
        &m,
        NewBankAccount {
            name: "Operativa".into(),
            bank_name: "Banco Ficticio".into(),
            account_last4: "0042".into(),
            ledger_account_id: a["102-01"],
        },
    )
    .await?;

    // Cobro registrado en libros: banco 1160 / clientes 1160.
    let e = entries::create(
        &mut tx,
        s.mh,
        &m,
        EntryInput {
            kind: "ingreso".into(),
            entry_date: d(2026, 12, 4),
            concept: "Cobro factura A-1".into(),
            lines: vec![
                line(a["102-01"], dec!(1160.00), dec!(0)),
                line(a["105-01"], dec!(0), dec!(1160.00)),
            ],
        },
    )
    .await?;
    entries::post(&mut tx, &m, e.summary.id, e.summary.row_version).await?;

    let csv = "fecha,descripcion,referencia,cargo,abono,saldo\n\
               2026-12-05,SPEI cliente,A1,,1160.00,1160.00\n\
               2026-12-06,Comision SPEI,,5.80,,1154.20\n\
               2026-12-06,Comision SPEI,,5.80,,1148.40\n";
    let r = banks::import_csv(&mut tx, s.mh, &m, bank.id, csv).await?;
    assert_eq!((r.inserted, r.duplicates), (3, 0));
    let r = banks::import_csv(&mut tx, s.mh, &m, bank.id, csv).await?;
    assert_eq!((r.inserted, r.duplicates), (0, 3), "reimportar no duplica");

    let lines = banks::lines(&mut tx, &m, bank.id, Some("pending")).await?;
    let deposit = lines
        .iter()
        .find(|l| l.amount == dec!(1160.00))
        .expect("depósito");
    let cands = banks::candidates(&mut tx, &m, deposit.id).await?;
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].days_apart, 1);
    // Conciliar con el renglón de clientes (otra cuenta) se rechaza.
    tx.commit().await?;
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    assert!(banks::match_line(&mut tx, &m, deposit.id, e.summary.id, 2)
        .await
        .is_err());
    drop(tx);
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    let ok = banks::match_line(&mut tx, &m, deposit.id, e.summary.id, 1).await?;
    assert_eq!(ok.status, "matched");
    // El mismo renglón contable no concilia dos movimientos.
    assert!(banks::candidates(&mut tx, &m, deposit.id).await?.is_empty());

    // Comisión sin póliza: se crea, contabiliza y concilia.
    let fee = lines
        .iter()
        .find(|l| l.amount == dec!(-5.80))
        .expect("comisión");
    let done = banks::entry_from_line(
        &mut tx,
        s.mh,
        &m,
        fee.id,
        FromLine {
            counter_account_id: a["701-10"],
            concept: None,
        },
    )
    .await?;
    assert_eq!(done.status, "matched");
    let accounts = banks::list_accounts(&mut tx, &m).await?;
    assert_eq!(accounts[0].ledger_balance, dec!(1154.20));
    assert_eq!(accounts[0].statement_balance, Some(dec!(1148.40)));
    assert_eq!(accounts[0].pending_count, 1);
    tx.commit().await?;

    // Un movimiento del banco no se reescribe.
    let (mut tx, _) = ctx(&db, s.mh, s.hugo).await;
    assert!(
        sqlx::query("UPDATE mh.bank_statement_lines SET amount = 1 WHERE id = $1")
            .bind(deposit.id)
            .execute(&mut *tx)
            .await
            .is_err()
    );
    drop(tx);
    db.drop().await;
    Ok(())
}
