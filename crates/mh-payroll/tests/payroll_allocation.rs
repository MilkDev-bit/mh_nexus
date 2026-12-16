//! Reparto manual de nómina por obra: solo RH, tope por recibo, la
//! rentabilidad ve el total por obra (concepto `nomina`) sin personas, y un
//! recibo cancelado sale del costo.

use mh_core::{CompanyId, UserId};
use mh_db::testing::TestDb;
use mh_db::{begin_company_tx, load_membership, Membership, Tx};
use mh_payroll::cfdi_nomina::{sample_xml, Sample};
use mh_payroll::{
    AllocateRun, AmountSplit, CancelReceipt, PayrollError, PercentSplit, SetAllocations,
};
use rust_decimal::Decimal;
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
        uuid: "3D4E5F60-7182-4C9D-8EAF-2A3B4C5D6E7F",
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
        uuid: "4E5F6071-8293-4DAE-9FB0-3B4C5D6E7F80",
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

async fn project_of(db: &TestDb, c: CompanyId) -> anyhow::Result<(Uuid, Uuid)> {
    Ok(
        sqlx::query_as("SELECT id, sales_order_id FROM mh.projects WHERE company_id = $1 LIMIT 1")
            .bind(c.0)
            .fetch_one(&db.admin)
            .await?,
    )
}

async fn nomina_of(db: &TestDb, c: CompanyId, u: UserId, project: Uuid) -> Decimal {
    let (mut tx, m) = ctx(db, c, u).await;
    let d = mh_sales::profitability::detail(&mut tx, &m, project)
        .await
        .expect("detalle");
    d.por_categoria
        .iter()
        .find(|b| b.bucket == "nomina")
        .map(|b| b.monto)
        .unwrap_or_default()
}

#[tokio::test]
async fn manual_allocation_feeds_profitability() -> anyhow::Result<()> {
    let db = TestDb::new().await?;
    let s = db.seed.clone();

    // Obras: la del seed y una segunda en MH; una de CFN para probar cruce.
    let (obra_a, so) = project_of(&db, s.mh).await?;
    let obra_b = Uuid::new_v4();
    let mut atx = db.admin.begin().await?;
    sqlx::query("SELECT set_config('app.current_company_id', $1, true), set_config('app.current_user_id', $2, true)")
        .bind(s.mh.0.to_string())
        .bind(s.fer.0.to_string())
        .execute(&mut *atx)
        .await?;
    sqlx::query(
        "INSERT INTO mh.projects (company_id, id, name, sales_order_id, contract_amount) \
         VALUES ($1, $2, 'Obra B', $3, '50000.00')",
    )
    .bind(s.mh.0)
    .bind(obra_b)
    .bind(so)
    .execute(&mut *atx)
    .await?;
    atx.commit().await?;
    let (obra_cfn, _) = project_of(&db, s.cfn).await?;

    let (mut tx, m) = ctx(&db, s.mh, s.iris).await;
    let a = mh_payroll::import_xml(&mut tx, s.mh, &m, sample_xml(&juan()).as_bytes()).await?;
    let b = mh_payroll::import_xml(&mut tx, s.mh, &m, sample_xml(&maria()).as_bytes()).await?;
    tx.commit().await?;
    let (run, juan_r, maria_r) = (a.run_id, a.receipt_id, b.receipt_id);

    // Ventas y Contabilidad no reparten; Contabilidad ve totales, no personas.
    let (mut tx, m) = ctx(&db, s.mh, s.ana).await;
    let r = mh_payroll::allocate_run(
        &mut tx,
        s.mh,
        &m,
        run,
        AllocateRun {
            splits: vec![PercentSplit {
                project_id: obra_a,
                percent: dec!(100),
            }],
        },
    )
    .await;
    assert!(matches!(r, Err(PayrollError::Forbidden)));
    drop(tx);
    let (mut tx, m) = ctx(&db, s.mh, s.hugo).await;
    assert!(matches!(
        mh_payroll::allocations(&mut tx, &m, juan_r).await,
        Err(PayrollError::Forbidden)
    ));
    let sum = mh_payroll::run_allocations(&mut tx, &m, run).await?;
    assert_eq!(sum.unallocated, dec!(12750.00));
    drop(tx);

    // Porcentajes inválidos.
    let (mut tx, m) = ctx(&db, s.mh, s.iris).await;
    let over = mh_payroll::allocate_run(
        &mut tx,
        s.mh,
        &m,
        run,
        AllocateRun {
            splits: vec![
                PercentSplit {
                    project_id: obra_a,
                    percent: dec!(70),
                },
                PercentSplit {
                    project_id: obra_b,
                    percent: dec!(40),
                },
            ],
        },
    )
    .await;
    assert!(matches!(over, Err(PayrollError::Invalid(_))));
    drop(tx);

    // RH reparte toda la nómina 60/40.
    let (mut tx, m) = ctx(&db, s.mh, s.iris).await;
    let sum = mh_payroll::allocate_run(
        &mut tx,
        s.mh,
        &m,
        run,
        AllocateRun {
            splits: vec![
                PercentSplit {
                    project_id: obra_a,
                    percent: dec!(60),
                },
                PercentSplit {
                    project_id: obra_b,
                    percent: dec!(40),
                },
            ],
        },
    )
    .await?;
    assert_eq!(sum.allocated, dec!(12750.00));
    assert_eq!(sum.unallocated, Decimal::ZERO);
    tx.commit().await?;

    // Juan se corrige a mano: todo a la obra A. Más de su percepción no.
    let (mut tx, m) = ctx(&db, s.mh, s.iris).await;
    let too_much = mh_payroll::set_allocations(
        &mut tx,
        s.mh,
        &m,
        juan_r,
        SetAllocations {
            splits: vec![AmountSplit {
                project_id: obra_a,
                amount: dec!(9750.01),
            }],
        },
    )
    .await;
    assert!(matches!(too_much, Err(PayrollError::Invalid(_))));
    drop(tx);
    let (mut tx, m) = ctx(&db, s.mh, s.iris).await;
    let got = mh_payroll::set_allocations(
        &mut tx,
        s.mh,
        &m,
        juan_r,
        SetAllocations {
            splits: vec![AmountSplit {
                project_id: obra_a,
                amount: dec!(9750.00),
            }],
        },
    )
    .await?;
    assert_eq!(got.len(), 1);
    tx.commit().await?;

    // Una obra de otra razón social no existe aquí.
    let (mut tx, m) = ctx(&db, s.mh, s.iris).await;
    let cross = mh_payroll::set_allocations(
        &mut tx,
        s.mh,
        &m,
        maria_r,
        SetAllocations {
            splits: vec![AmountSplit {
                project_id: obra_cfn,
                amount: dec!(10),
            }],
        },
    )
    .await;
    assert!(cross.is_err(), "obra de CFN rechazada");
    drop(tx);

    // Rentabilidad (ana tiene CAN_VIEW_PROFITABILITY): A = 9750 + 60% de 3000.
    assert_eq!(nomina_of(&db, s.mh, s.ana, obra_a).await, dec!(11550.00));
    assert_eq!(nomina_of(&db, s.mh, s.ana, obra_b).await, dec!(1200.00));
    // ...pero no ve el reparto por persona.
    let (mut tx, _) = ctx(&db, s.mh, s.ana).await;
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM mh.payroll_allocations")
        .fetch_one(&mut *tx)
        .await?;
    assert_eq!(n, 0, "RLS: solo RH ve el reparto por recibo");
    drop(tx);

    // María se cancela: su parte sale de las obras y ya no se reparte.
    let (mut tx, m) = ctx(&db, s.mh, s.iris).await;
    mh_payroll::cancel_receipt(
        &mut tx,
        &m,
        maria_r,
        CancelReceipt {
            reason: "CFDI cancelado en el SAT".into(),
        },
    )
    .await?;
    tx.commit().await?;
    assert_eq!(nomina_of(&db, s.mh, s.ana, obra_a).await, dec!(9750.00));
    assert_eq!(nomina_of(&db, s.mh, s.ana, obra_b).await, Decimal::ZERO);
    let (mut tx, m) = ctx(&db, s.mh, s.iris).await;
    let again = mh_payroll::set_allocations(
        &mut tx,
        s.mh,
        &m,
        maria_r,
        SetAllocations {
            splits: vec![AmountSplit {
                project_id: obra_a,
                amount: dec!(10),
            }],
        },
    )
    .await;
    assert!(matches!(again, Err(PayrollError::Conflict(_))));
    Ok(())
}
