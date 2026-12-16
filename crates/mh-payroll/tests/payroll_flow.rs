//! Nómina: importación idempotente, rechazo de recibos de otro patrón,
//! acceso por rol (RH ve personas; Contabilidad solo totales), cuadre
//! contra CONTPAQi, cancelación y póliza que cierra la nómina.

use mh_accounting::chart::{self, NewAccount};
use mh_accounting::entries;
use mh_core::{CompanyId, UserId};
use mh_db::testing::TestDb;
use mh_db::{begin_company_tx, load_membership, Membership, Tx};
use mh_payroll::cfdi_nomina::{sample_xml, Sample};
use mh_payroll::{CancelReceipt, ControlNet, EntryAccounts, ImportStatus, PayrollError};
use rust_decimal_macros::dec;
use uuid::Uuid;

async fn ctx(db: &TestDb, c: CompanyId, u: UserId) -> (Tx, Membership) {
    let mut tx = begin_company_tx(&db.app, c, u).await.expect("tx");
    let m = load_membership(&mut tx, u)
        .await
        .expect("m")
        .expect("miembro");
    (tx, m)
}

fn juan() -> Sample<'static> {
    Sample {
        uuid: "1B2C3D4E-5F60-4A7B-8C9D-0E1F2A3B4C5D",
        issuer: "MSE150301AB1",
        employee_rfc: "PEGJ900101AB1",
        name: "JUAN PEREZ GARCIA",
        curp: "PEGJ900101HNLRRN09",
        number: "17",
        start: "2026-12-01",
        end: "2026-12-15",
        pay: "2026-12-15",
        salary: "9750.00",
        isr: "1050.40",
        imss: "245.10",
        subsidy: "0",
    }
}

fn maria() -> Sample<'static> {
    Sample {
        uuid: "2C3D4E5F-6071-4B8C-9DAE-1F2A3B4C5D6E",
        employee_rfc: "LOMM920315CD2",
        name: "MARIA LOPEZ MARTINEZ",
        curp: "LOMM920315MNLPRR02",
        number: "18",
        salary: "3000.00",
        isr: "0.00",
        imss: "80.00",
        subsidy: "120.00",
        ..juan()
    }
}

async fn account(
    tx: &mut Tx,
    c: CompanyId,
    m: &Membership,
    code: &str,
    nature: &str,
    sat: &str,
) -> Uuid {
    chart::create(
        tx,
        c,
        m,
        NewAccount {
            code: code.into(),
            name: format!("Cuenta {code}"),
            nature: nature.into(),
            sat_code: Some(sat.into()),
            parent_code: None,
            postable: true,
        },
    )
    .await
    .expect("cuenta")
    .id
}

#[tokio::test]
async fn import_reconcile_and_post() -> anyhow::Result<()> {
    let db = TestDb::new().await?;
    let s = db.seed.clone();

    // RH importa dos recibos; repetir uno es idempotente.
    let (mut tx, m) = ctx(&db, s.mh, s.iris).await;
    let a = mh_payroll::import_xml(&mut tx, s.mh, &m, sample_xml(&juan()).as_bytes()).await?;
    assert_eq!(a.status, ImportStatus::Imported);
    assert!(a.issues.is_empty());
    let b = mh_payroll::import_xml(&mut tx, s.mh, &m, sample_xml(&maria()).as_bytes()).await?;
    assert_eq!(b.run_id, a.run_id, "mismo periodo = misma nómina");
    let again = mh_payroll::import_xml(&mut tx, s.mh, &m, sample_xml(&juan()).as_bytes()).await?;
    assert_eq!(again.status, ImportStatus::Duplicate);
    assert_eq!(again.receipt_id, a.receipt_id);

    // Recibo de otro patrón (RFC de MJGV): no entra a MH.
    let other = Sample {
        uuid: "3D4E5F60-7182-4C9D-AEBF-2A3B4C5D6E7F",
        issuer: "GOVM900215XY9",
        ..juan()
    };
    assert!(matches!(
        mh_payroll::import_xml(&mut tx, s.mh, &m, sample_xml(&other).as_bytes()).await,
        Err(PayrollError::Invalid(_))
    ));

    let run = mh_payroll::get_run(&mut tx, &m, a.run_id).await?;
    assert_eq!(run.receipt_count, 2);
    assert_eq!(run.perceptions, dec!(12750.00));
    assert_eq!(run.other_payments, dec!(120.00));
    assert_eq!(run.deductions, dec!(1375.50));
    assert_eq!(run.isr_withheld, dec!(1050.40));
    assert_eq!(run.imss_withheld, dec!(325.10));
    assert_eq!(run.net, dec!(11494.50));
    let lines = mh_payroll::receipt_lines(&mut tx, &m, a.receipt_id).await?;
    assert_eq!(lines.len(), 3);

    // Un recibo importado no se edita (sin permiso de columna).
    let r = sqlx::query("UPDATE mh.payroll_receipts SET net = 1 WHERE id = $1")
        .bind(a.receipt_id)
        .execute(&mut *tx)
        .await;
    assert!(r.is_err());
    drop(tx);

    // Se repite fuera de la transacción fallida.
    let (mut tx, m) = ctx(&db, s.mh, s.iris).await;
    for x in [juan(), maria()] {
        mh_payroll::import_xml(&mut tx, s.mh, &m, sample_xml(&x).as_bytes()).await?;
    }
    // Un tercero que luego se cancela (el CFDI se canceló en CONTPAQi).
    let pedro = Sample {
        uuid: "4E5F6071-8293-4DAE-BFC0-3B4C5D6E7F80",
        employee_rfc: "RAPP880520EF3",
        name: "PEDRO RAMIREZ PEÑA",
        curp: "RAPP880520HNLMXD05",
        number: "19",
        ..juan()
    };
    let p = mh_payroll::import_xml(&mut tx, s.mh, &m, sample_xml(&pedro).as_bytes()).await?;
    assert_eq!(
        mh_payroll::get_run(&mut tx, &m, p.run_id)
            .await?
            .receipt_count,
        3
    );
    mh_payroll::cancel_receipt(
        &mut tx,
        &m,
        p.receipt_id,
        CancelReceipt {
            reason: "Cancelado en CONTPAQi por error de periodo".into(),
        },
    )
    .await?;
    let run = mh_payroll::get_run(&mut tx, &m, p.run_id).await?;
    assert_eq!(run.receipt_count, 2);
    assert_eq!(run.net, dec!(11494.50));
    // Neto de control distinto: la póliza no debe salir.
    let run = mh_payroll::set_control_net(
        &mut tx,
        &m,
        run.id,
        ControlNet {
            control_net: Some(dec!(11500.00)),
        },
    )
    .await?;
    assert_eq!(run.control_difference, Some(dec!(5.50)));
    let run_id = run.id;
    tx.commit().await?;

    // Ventas no entra a nómina.
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await;
    assert!(matches!(
        mh_payroll::list_runs(&mut tx, &m).await,
        Err(PayrollError::Forbidden)
    ));
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM mh.payroll_runs")
        .fetch_one(&mut *tx)
        .await?;
    assert_eq!(n, 0, "RLS oculta nóminas a Ventas");
    drop(tx);

    // Contabilidad: ve totales, no personas.
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    assert_eq!(mh_payroll::list_runs(&mut tx, &m).await?.len(), 1);
    assert!(matches!(
        mh_payroll::receipts(&mut tx, &m, run_id).await,
        Err(PayrollError::Forbidden)
    ));
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM mh.payroll_receipts")
        .fetch_one(&mut *tx)
        .await?;
    assert_eq!(n, 0, "RLS oculta recibos a Contabilidad");
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM mh.payroll_employees")
        .fetch_one(&mut *tx)
        .await?;
    assert_eq!(n, 0);

    let sueldos = account(&mut tx, s.mh, &m, "601-01", "D", "601.01").await;
    let otros = account(&mut tx, s.mh, &m, "113-01", "D", "113.01").await;
    let isr = account(&mut tx, s.mh, &m, "216-01", "A", "216.01").await;
    let imss = account(&mut tx, s.mh, &m, "211-01", "A", "211.01").await;
    let neto = account(&mut tx, s.mh, &m, "205-01", "A", "205.01").await;
    let accounts = || EntryAccounts {
        perceptions_account_id: sueldos,
        other_payments_account_id: Some(otros),
        isr_account_id: Some(isr),
        imss_account_id: Some(imss),
        other_deductions_account_id: None,
        net_account_id: neto,
    };
    let r = mh_payroll::generate_entry(&mut tx, s.mh, &m, run_id, accounts()).await;
    assert!(
        matches!(r, Err(PayrollError::Invalid(ref msg)) if msg.contains("CONTPAQi")),
        "{r:?}"
    );
    tx.commit().await?;

    // RH corrige el neto de control; Contabilidad no puede tocarlo.
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    assert!(
        mh_payroll::set_control_net(&mut tx, &m, run_id, ControlNet { control_net: None })
            .await
            .is_err()
    );
    drop(tx);
    let (mut tx, m) = ctx(&db, s.mh, s.iris).await;
    mh_payroll::set_control_net(
        &mut tx,
        &m,
        run_id,
        ControlNet {
            control_net: Some(dec!(11494.50)),
        },
    )
    .await?;
    // RH no genera pólizas.
    assert!(matches!(
        mh_payroll::generate_entry(&mut tx, s.mh, &m, run_id, accounts()).await,
        Err(PayrollError::Forbidden)
    ));
    tx.commit().await?;

    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    let run = mh_payroll::generate_entry(&mut tx, s.mh, &m, run_id, accounts()).await?;
    let entry_id = run.entry_id.expect("póliza");
    assert_eq!(run.entry_status.as_deref(), Some("draft"));
    let e = entries::get(&mut tx, &m, entry_id).await?;
    assert_eq!(e.summary.source, "payroll");
    assert_eq!(e.summary.kind, "diario");
    let debit: rust_decimal::Decimal = e.lines.iter().map(|l| l.debit).sum();
    let credit: rust_decimal::Decimal = e.lines.iter().map(|l| l.credit).sum();
    assert_eq!(debit, dec!(12870.00));
    assert_eq!(debit, credit);
    assert!(matches!(
        mh_payroll::generate_entry(&mut tx, s.mh, &m, run_id, accounts()).await,
        Err(PayrollError::Conflict(_))
    ));
    tx.commit().await?;

    // Con póliza, la nómina queda cerrada.
    let (mut tx, m) = ctx(&db, s.mh, s.iris).await;
    let late = Sample {
        uuid: "5F607182-93A4-4EBF-C0D1-4C5D6E7F8091",
        employee_rfc: "SAHL950710GH4",
        name: "LUISA SANCHEZ HERRERA",
        curp: "SAHL950710MNLNRS07",
        number: "20",
        ..juan()
    };
    assert!(matches!(
        mh_payroll::import_xml(&mut tx, s.mh, &m, sample_xml(&late).as_bytes()).await,
        Err(PayrollError::Conflict(_))
    ));
    drop(tx);
    let (mut tx, m) = ctx(&db, s.mh, s.iris).await;
    assert!(matches!(
        mh_payroll::cancel_receipt(
            &mut tx,
            &m,
            a.receipt_id,
            CancelReceipt {
                reason: "intento tardío".into()
            }
        )
        .await,
        Err(PayrollError::Conflict(_))
    ));
    drop(tx);

    // Otra razón social no ve nada de MH.
    let (mut tx, _) = ctx(&db, s.mjgv, s.ana).await;
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM mh.payroll_runs")
        .fetch_one(&mut *tx)
        .await?;
    assert_eq!(n, 0);
    drop(tx);

    db.drop().await;
    Ok(())
}
