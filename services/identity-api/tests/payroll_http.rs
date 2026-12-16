//! Nómina por HTTP: importación XML, permisos por rol y aislamiento.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use identity_api::{router, AppState};
use mh_core::CompanyId;
use mh_db::testing::TestDb;
use mh_payroll::cfdi_nomina::{sample_xml, Sample};
use serde_json::Value;
use tower::ServiceExt;

async fn req(
    app: &Router,
    method: Method,
    path: &str,
    token: &str,
    company: CompanyId,
    body: Option<(&str, Vec<u8>)>,
) -> anyhow::Result<(StatusCode, Value)> {
    let b = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("x-company-id", company.to_string());
    let r = match body {
        Some((ct, bytes)) => b.header("content-type", ct).body(Body::from(bytes))?,
        None => b.body(Body::empty())?,
    };
    let res = app.clone().oneshot(r).await?;
    let status = res.status();
    let bytes = res.into_body().collect().await?.to_bytes();
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

fn sample() -> Sample<'static> {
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

#[tokio::test]
async fn payroll_over_http() -> anyhow::Result<()> {
    let db = TestDb::new().await?;
    let s = db.seed.clone();
    let app = router(AppState::new(db.app.clone(), None));
    let xml = sample_xml(&sample()).into_bytes();
    let path = "/api/v1/payroll/receipts/import";

    // Tipo de contenido obligatorio.
    let (st, _) = req(
        &app,
        Method::POST,
        path,
        &s.iris_token,
        s.mh,
        Some(("text/plain", xml.clone())),
    )
    .await?;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // Ventas y Contabilidad no importan.
    for t in [&s.ana_token, &s.hugo_token] {
        let (st, _) = req(
            &app,
            Method::POST,
            path,
            t,
            s.mh,
            Some(("application/xml", xml.clone())),
        )
        .await?;
        assert_eq!(st, StatusCode::FORBIDDEN);
    }
    // RH importa; repetir devuelve 200 duplicado.
    let (st, r) = req(
        &app,
        Method::POST,
        path,
        &s.iris_token,
        s.mh,
        Some(("application/xml", xml.clone())),
    )
    .await?;
    assert_eq!(st, StatusCode::CREATED, "{r}");
    assert_eq!(r["net"], "8454.50", "importes como texto");
    let run = r["run_id"].as_str().unwrap_or_default().to_string();
    let (st, r) = req(
        &app,
        Method::POST,
        path,
        &s.iris_token,
        s.mh,
        Some(("text/xml", xml.clone())),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(r["status"], "duplicate");

    // El mismo XML no entra en otra razón social (RFC emisor distinto).
    let (st, _) = req(
        &app,
        Method::POST,
        path,
        &s.fer_token,
        s.mjgv,
        Some(("application/xml", xml.clone())),
    )
    .await?;
    assert!(
        st == StatusCode::FORBIDDEN || st == StatusCode::UNPROCESSABLE_ENTITY,
        "{st}"
    );

    // XML que no es de nómina: 422.
    let bad = String::from_utf8(xml.clone())?
        .replace("TipoDeComprobante=\"N\"", "TipoDeComprobante=\"I\"");
    let (st, _) = req(
        &app,
        Method::POST,
        path,
        &s.iris_token,
        s.mh,
        Some(("application/xml", bad.into_bytes())),
    )
    .await?;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);

    // Contabilidad ve totales pero no recibos.
    let (st, runs) = req(
        &app,
        Method::GET,
        "/api/v1/payroll/runs",
        &s.hugo_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(runs.as_array().map(Vec::len), Some(1));
    assert_eq!(runs[0]["receipt_count"], 1);
    let rp = format!("/api/v1/payroll/runs/{run}/receipts");
    let (st, _) = req(&app, Method::GET, &rp, &s.hugo_token, s.mh, None).await?;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, rec) = req(&app, Method::GET, &rp, &s.iris_token, s.mh, None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(rec[0]["employee_rfc"], "PEGJ900101AB1");

    // Ventas no ve nada.
    let (st, _) = req(
        &app,
        Method::GET,
        "/api/v1/payroll/runs",
        &s.ana_token,
        s.mh,
        None,
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Reparto por obra: RH reparte; Ventas no; Contabilidad ve el total por obra.
    let (project,): (uuid::Uuid,) =
        sqlx::query_as("SELECT id FROM mh.projects WHERE company_id = $1 LIMIT 1")
            .bind(s.mh.0)
            .fetch_one(&db.admin)
            .await?;
    let ap = format!("/api/v1/payroll/runs/{run}/allocations");
    let body = serde_json::json!({"splits": [{"project_id": project, "percent": "100"}]});
    let (st, _) = req(
        &app,
        Method::POST,
        &ap,
        &s.ana_token,
        s.mh,
        Some(("application/json", serde_json::to_vec(&body)?)),
    )
    .await?;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, sum) = req(
        &app,
        Method::POST,
        &ap,
        &s.iris_token,
        s.mh,
        Some(("application/json", serde_json::to_vec(&body)?)),
    )
    .await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sum["unallocated"], "0.00");
    let (st, sum) = req(&app, Method::GET, &ap, &s.hugo_token, s.mh, None).await?;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(sum["projects"].as_array().map(Vec::len), Some(1));
    let bad = serde_json::json!({"splits": [{"project_id": project, "amount": "1", "extra": 1}]});
    let rid = rec[0]["id"].as_str().unwrap_or_default();
    let (st, _) = req(
        &app,
        Method::POST,
        &format!("/api/v1/payroll/receipts/{rid}/allocations"),
        &s.iris_token,
        s.mh,
        Some(("application/json", serde_json::to_vec(&bad)?)),
    )
    .await?;
    assert!(st.is_client_error());

    db.drop().await;
    Ok(())
}
