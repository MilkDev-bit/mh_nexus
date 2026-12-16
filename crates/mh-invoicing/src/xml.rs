//! Generación del XML CFDI 4.0 **sin sellar**: ingreso (tipo I) y Recibo
//! Electrónico de Pago (tipo P, complemento Pagos 2.0).
//!
//! No incluye `Sello`, `NoCertificado` ni `Certificado`: MH Nexus no guarda
//! el CSD. Sellar y timbrar es trabajo del PAC (o de un firmador con el CSD
//! fuera de este sistema). Hasta entonces el XML NO es un CFDI válido.
//!
//! El constructor es propio y mínimo (sin dependencias): escapa atributos y
//! produce siempre el mismo texto para los mismos datos.

use chrono::NaiveDateTime;
use rust_decimal::{Decimal, RoundingStrategy};
use uuid::Uuid;

pub const NS_CFDI: &str = "http://www.sat.gob.mx/cfd/4";
pub const NS_PAGOS: &str = "http://www.sat.gob.mx/Pagos20";
const XSD_CFDI: &str = "http://www.sat.gob.mx/sitio_internet/cfd/4/cfdv40.xsd";
const XSD_PAGOS: &str = "http://www.sat.gob.mx/sitio_internet/cfd/Pagos/Pagos20.xsd";

// ---------------------------------------------------------------------
// Constructor mínimo
// ---------------------------------------------------------------------
pub struct El {
    name: &'static str,
    attrs: Vec<(&'static str, String)>,
    children: Vec<El>,
}

impl El {
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            attrs: Vec::new(),
            children: Vec::new(),
        }
    }
    pub fn a(mut self, k: &'static str, v: impl Into<String>) -> Self {
        self.attrs.push((k, v.into()));
        self
    }
    pub fn opt(self, k: &'static str, v: Option<impl Into<String>>) -> Self {
        match v {
            Some(v) => self.a(k, v),
            None => self,
        }
    }
    pub fn child(mut self, c: El) -> Self {
        self.children.push(c);
        self
    }
    pub fn children(mut self, cs: impl IntoIterator<Item = El>) -> Self {
        self.children.extend(cs);
        self
    }
    fn render(&self, out: &mut String, depth: usize) {
        out.push_str(&"  ".repeat(depth));
        out.push('<');
        out.push_str(self.name);
        for (k, v) in &self.attrs {
            out.push(' ');
            out.push_str(k);
            out.push_str("=\"");
            escape_attr(v, out);
            out.push('"');
        }
        if self.children.is_empty() {
            out.push_str("/>\n");
            return;
        }
        out.push_str(">\n");
        for c in &self.children {
            c.render(out, depth + 1);
        }
        out.push_str(&"  ".repeat(depth));
        out.push_str("</");
        out.push_str(self.name);
        out.push_str(">\n");
    }
}

fn escape_attr(v: &str, out: &mut String) {
    for ch in v.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            '\t' => out.push_str("&#x9;"),
            c if (c as u32) < 0x20 => {} // control: no es XML válido
            c => out.push(c),
        }
    }
}

pub fn document(root: &El) -> String {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    root.render(&mut s, 0);
    s
}

// ---------------------------------------------------------------------
// Formato numérico
// ---------------------------------------------------------------------
/// Importe con exactamente 2 decimales (MXN/USD).
pub fn money(d: Decimal) -> String {
    let mut x = d.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero);
    x.rescale(2);
    x.to_string()
}

/// Cantidad o valor unitario: hasta 6 decimales, sin ceros sobrantes.
pub fn qty(d: Decimal) -> String {
    let x = d
        .round_dp_with_strategy(6, RoundingStrategy::MidpointAwayFromZero)
        .normalize();
    x.to_string()
}

/// TasaOCuota con 6 decimales ("0.160000").
pub fn rate(d: Decimal) -> String {
    let mut x = d.round_dp_with_strategy(6, RoundingStrategy::MidpointAwayFromZero);
    x.rescale(6);
    x.to_string()
}

pub fn fecha(f: NaiveDateTime) -> String {
    f.format("%Y-%m-%dT%H:%M:%S").to_string()
}

// ---------------------------------------------------------------------
// CFDI de ingreso
// ---------------------------------------------------------------------
pub struct Party {
    pub rfc: String,
    pub nombre: String,
    pub regimen: String,
}

pub struct Receptor {
    pub rfc: String,
    pub nombre: String,
    pub cp: String,
    pub regimen: String,
    pub uso: String,
}

pub struct Concepto {
    pub clave_prod_serv: String,
    pub no_identificacion: Option<String>,
    pub cantidad: Decimal,
    pub clave_unidad: String,
    pub unidad: String,
    pub descripcion: String,
    pub valor_unitario: Decimal,
    pub importe: Decimal,
    pub objeto_imp: String,
    pub tasa_iva: Decimal,
    pub iva: Decimal,
    pub tasa_retencion: Decimal,
    pub retencion: Decimal,
}

pub struct Ingreso {
    pub serie: String,
    pub folio: i64,
    pub fecha: NaiveDateTime,
    pub forma_pago: String,
    pub metodo_pago: String,
    pub condiciones: Option<String>,
    pub moneda: String,
    pub tipo_cambio: Decimal,
    pub exportacion: String,
    pub lugar_expedicion: String,
    pub emisor: Party,
    pub receptor: Receptor,
    pub sustituye: Option<Uuid>,
    pub conceptos: Vec<Concepto>,
    pub subtotal: Decimal,
    pub total: Decimal,
}

/// Traslados agrupados por tasa: (tasa, base, importe).
fn traslados(cs: &[Concepto]) -> Vec<(Decimal, Decimal, Decimal)> {
    let mut g: Vec<(Decimal, Decimal, Decimal)> = Vec::new();
    for c in cs.iter().filter(|c| c.objeto_imp == "02") {
        match g.iter_mut().find(|x| x.0 == c.tasa_iva) {
            Some(x) => {
                x.1 += c.importe;
                x.2 += c.iva;
            }
            None => g.push((c.tasa_iva, c.importe, c.iva)),
        }
    }
    g.sort_by_key(|x| std::cmp::Reverse(x.0));
    g
}

pub fn ingreso(x: &Ingreso) -> String {
    let tras = traslados(&x.conceptos);
    let total_tras: Decimal = tras.iter().map(|t| t.2).sum();
    let total_ret: Decimal = x.conceptos.iter().map(|c| c.retencion).sum();

    let mut root = El::new("cfdi:Comprobante")
        .a("xmlns:cfdi", NS_CFDI)
        .a("xmlns:xsi", "http://www.w3.org/2001/XMLSchema-instance")
        .a("xsi:schemaLocation", format!("{NS_CFDI} {XSD_CFDI}"))
        .a("Version", "4.0")
        .a("Serie", &x.serie)
        .a("Folio", x.folio.to_string())
        .a("Fecha", fecha(x.fecha))
        .a("FormaPago", &x.forma_pago)
        .opt("CondicionesDePago", x.condiciones.clone())
        .a("SubTotal", money(x.subtotal))
        .a("Moneda", &x.moneda)
        .opt(
            "TipoCambio",
            (x.moneda != "MXN").then(|| qty(x.tipo_cambio)),
        )
        .a("Total", money(x.total))
        .a("TipoDeComprobante", "I")
        .a("Exportacion", &x.exportacion)
        .a("MetodoPago", &x.metodo_pago)
        .a("LugarExpedicion", &x.lugar_expedicion);

    if let Some(u) = x.sustituye {
        root = root.child(
            El::new("cfdi:CfdiRelacionados")
                .a("TipoRelacion", "04")
                .child(El::new("cfdi:CfdiRelacionado").a("UUID", u.to_string().to_uppercase())),
        );
    }
    root = root
        .child(
            El::new("cfdi:Emisor")
                .a("Rfc", &x.emisor.rfc)
                .a("Nombre", &x.emisor.nombre)
                .a("RegimenFiscal", &x.emisor.regimen),
        )
        .child(
            El::new("cfdi:Receptor")
                .a("Rfc", &x.receptor.rfc)
                .a("Nombre", &x.receptor.nombre)
                .a("DomicilioFiscalReceptor", &x.receptor.cp)
                .a("RegimenFiscalReceptor", &x.receptor.regimen)
                .a("UsoCFDI", &x.receptor.uso),
        )
        .child(El::new("cfdi:Conceptos").children(x.conceptos.iter().map(concepto)));

    if !tras.is_empty() || total_ret > Decimal::ZERO {
        let mut imp = El::new("cfdi:Impuestos");
        if total_ret > Decimal::ZERO {
            imp = imp.a("TotalImpuestosRetenidos", money(total_ret));
        }
        if !tras.is_empty() {
            imp = imp.a("TotalImpuestosTrasladados", money(total_tras));
        }
        if total_ret > Decimal::ZERO {
            imp = imp.child(
                El::new("cfdi:Retenciones").child(
                    El::new("cfdi:Retencion")
                        .a("Impuesto", "002")
                        .a("Importe", money(total_ret)),
                ),
            );
        }
        if !tras.is_empty() {
            imp = imp.child(
                El::new("cfdi:Traslados").children(tras.iter().map(|(t, b, i)| {
                    El::new("cfdi:Traslado")
                        .a("Base", money(*b))
                        .a("Impuesto", "002")
                        .a("TipoFactor", "Tasa")
                        .a("TasaOCuota", rate(*t))
                        .a("Importe", money(*i))
                })),
            );
        }
        root = root.child(imp);
    }
    document(&root)
}

fn concepto(c: &Concepto) -> El {
    let mut el = El::new("cfdi:Concepto")
        .a("ClaveProdServ", &c.clave_prod_serv)
        .opt("NoIdentificacion", c.no_identificacion.clone())
        .a("Cantidad", qty(c.cantidad))
        .a("ClaveUnidad", &c.clave_unidad)
        .a("Unidad", &c.unidad)
        .a("Descripcion", &c.descripcion)
        .a("ValorUnitario", qty(c.valor_unitario))
        .a("Importe", money(c.importe))
        .a("ObjetoImp", &c.objeto_imp);
    if c.objeto_imp == "02" {
        let mut imp = El::new("cfdi:Impuestos").child(
            El::new("cfdi:Traslados").child(
                El::new("cfdi:Traslado")
                    .a("Base", money(c.importe))
                    .a("Impuesto", "002")
                    .a("TipoFactor", "Tasa")
                    .a("TasaOCuota", rate(c.tasa_iva))
                    .a("Importe", money(c.iva)),
            ),
        );
        if c.retencion > Decimal::ZERO {
            imp = imp.child(
                El::new("cfdi:Retenciones").child(
                    El::new("cfdi:Retencion")
                        .a("Base", money(c.importe))
                        .a("Impuesto", "002")
                        .a("TipoFactor", "Tasa")
                        .a("TasaOCuota", rate(c.tasa_retencion))
                        .a("Importe", money(c.retencion)),
                ),
            );
        }
        el = el.child(imp);
    }
    el
}

// ---------------------------------------------------------------------
// Recibo Electrónico de Pago (Pagos 2.0)
// ---------------------------------------------------------------------
/// Impuestos de la factura agrupados por tasa (base, importe), para
/// prorratear lo pagado en cada documento relacionado.
pub struct TaxGroup {
    pub tasa: Decimal,
    pub base: Decimal,
    pub iva: Decimal,
    pub tasa_retencion: Decimal,
    pub retencion: Decimal,
}

pub struct DoctoRelacionado {
    pub uuid: Uuid,
    pub serie: String,
    pub folio: i64,
    pub num_parcialidad: i32,
    pub saldo_anterior: Decimal,
    pub pagado: Decimal,
    pub saldo_insoluto: Decimal,
    pub total_factura: Decimal,
    pub grupos: Vec<TaxGroup>,
}

pub struct Pago {
    pub serie: String,
    pub folio: i64,
    pub fecha: NaiveDateTime,
    pub lugar_expedicion: String,
    pub emisor: Party,
    pub receptor_rfc: String,
    pub receptor_nombre: String,
    pub receptor_cp: String,
    pub receptor_regimen: String,
    pub fecha_pago: NaiveDateTime,
    pub forma_pago: String,
    pub monto: Decimal,
    pub num_operacion: Option<String>,
    pub doctos: Vec<DoctoRelacionado>,
}

fn prorrata(x: Decimal, pagado: Decimal, total: Decimal) -> Decimal {
    if total.is_zero() {
        return Decimal::ZERO;
    }
    (x * pagado / total).round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

pub fn pago(p: &Pago) -> String {
    // (tasa, base, importe) trasladados y retención total del pago.
    let mut tras: Vec<(Decimal, Decimal, Decimal)> = Vec::new();
    let mut ret_total = Decimal::ZERO;
    let mut doctos = Vec::new();
    for d in &p.doctos {
        let mut dr = El::new("pago20:DoctoRelacionado")
            .a("IdDocumento", d.uuid.to_string().to_uppercase())
            .a("Serie", &d.serie)
            .a("Folio", d.folio.to_string())
            .a("MonedaDR", "MXN")
            .a("EquivalenciaDR", "1")
            .a("NumParcialidad", d.num_parcialidad.to_string())
            .a("ImpSaldoAnt", money(d.saldo_anterior))
            .a("ImpPagado", money(d.pagado))
            .a("ImpSaldoInsoluto", money(d.saldo_insoluto))
            .a("ObjetoImpDR", if d.grupos.is_empty() { "01" } else { "02" });
        if !d.grupos.is_empty() {
            let mut imp = El::new("pago20:ImpuestosDR");
            let rets: Vec<El> = d
                .grupos
                .iter()
                .filter(|g| g.retencion > Decimal::ZERO)
                .map(|g| {
                    let base = prorrata(g.base, d.pagado, d.total_factura);
                    let imp = prorrata(g.retencion, d.pagado, d.total_factura);
                    ret_total += imp;
                    El::new("pago20:RetencionDR")
                        .a("BaseDR", money(base))
                        .a("ImpuestoDR", "002")
                        .a("TipoFactorDR", "Tasa")
                        .a("TasaOCuotaDR", rate(g.tasa_retencion))
                        .a("ImporteDR", money(imp))
                })
                .collect();
            if !rets.is_empty() {
                imp = imp.child(El::new("pago20:RetencionesDR").children(rets));
            }
            let trs: Vec<El> = d
                .grupos
                .iter()
                .map(|g| {
                    let base = prorrata(g.base, d.pagado, d.total_factura);
                    let iva = prorrata(g.iva, d.pagado, d.total_factura);
                    match tras.iter_mut().find(|t| t.0 == g.tasa) {
                        Some(t) => {
                            t.1 += base;
                            t.2 += iva;
                        }
                        None => tras.push((g.tasa, base, iva)),
                    }
                    El::new("pago20:TrasladoDR")
                        .a("BaseDR", money(base))
                        .a("ImpuestoDR", "002")
                        .a("TipoFactorDR", "Tasa")
                        .a("TasaOCuotaDR", rate(g.tasa))
                        .a("ImporteDR", money(iva))
                })
                .collect();
            imp = imp.child(El::new("pago20:TrasladosDR").children(trs));
            dr = dr.child(imp);
        }
        doctos.push(dr);
    }
    tras.sort_by_key(|x| std::cmp::Reverse(x.0));

    let mut totales = El::new("pago20:Totales");
    if ret_total > Decimal::ZERO {
        totales = totales.a("TotalRetencionesIVA", money(ret_total));
    }
    for (t, b, i) in &tras {
        let (kb, ki) = if *t == Decimal::new(16, 2) {
            ("TotalTrasladosBaseIVA16", "TotalTrasladosImpuestoIVA16")
        } else if *t == Decimal::new(8, 2) {
            ("TotalTrasladosBaseIVA8", "TotalTrasladosImpuestoIVA8")
        } else {
            ("TotalTrasladosBaseIVA0", "TotalTrasladosImpuestoIVA0")
        };
        totales = totales.a(kb, money(*b)).a(ki, money(*i));
    }
    totales = totales.a("MontoTotalPagos", money(p.monto));

    let mut pago = El::new("pago20:Pago")
        .a("FechaPago", fecha(p.fecha_pago))
        .a("FormaDePagoP", &p.forma_pago)
        .a("MonedaP", "MXN")
        .a("TipoCambioP", "1")
        .a("Monto", money(p.monto))
        .opt("NumOperacion", p.num_operacion.clone())
        .children(doctos);
    if !tras.is_empty() || ret_total > Decimal::ZERO {
        let mut ip = El::new("pago20:ImpuestosP");
        if ret_total > Decimal::ZERO {
            ip = ip.child(
                El::new("pago20:RetencionesP").child(
                    El::new("pago20:RetencionP")
                        .a("ImpuestoP", "002")
                        .a("ImporteP", money(ret_total)),
                ),
            );
        }
        if !tras.is_empty() {
            ip = ip.child(
                El::new("pago20:TrasladosP").children(tras.iter().map(|(t, b, i)| {
                    El::new("pago20:TrasladoP")
                        .a("BaseP", money(*b))
                        .a("ImpuestoP", "002")
                        .a("TipoFactorP", "Tasa")
                        .a("TasaOCuotaP", rate(*t))
                        .a("ImporteP", money(*i))
                })),
            );
        }
        pago = pago.child(ip);
    }

    let root = El::new("cfdi:Comprobante")
        .a("xmlns:cfdi", NS_CFDI)
        .a("xmlns:xsi", "http://www.w3.org/2001/XMLSchema-instance")
        .a("xmlns:pago20", NS_PAGOS)
        .a(
            "xsi:schemaLocation",
            format!("{NS_CFDI} {XSD_CFDI} {NS_PAGOS} {XSD_PAGOS}"),
        )
        .a("Version", "4.0")
        .a("Serie", &p.serie)
        .a("Folio", p.folio.to_string())
        .a("Fecha", fecha(p.fecha))
        .a("SubTotal", "0")
        .a("Moneda", "XXX")
        .a("Total", "0")
        .a("TipoDeComprobante", "P")
        .a("Exportacion", "01")
        .a("LugarExpedicion", &p.lugar_expedicion)
        .child(
            El::new("cfdi:Emisor")
                .a("Rfc", &p.emisor.rfc)
                .a("Nombre", &p.emisor.nombre)
                .a("RegimenFiscal", &p.emisor.regimen),
        )
        .child(
            El::new("cfdi:Receptor")
                .a("Rfc", &p.receptor_rfc)
                .a("Nombre", &p.receptor_nombre)
                .a("DomicilioFiscalReceptor", &p.receptor_cp)
                .a("RegimenFiscalReceptor", &p.receptor_regimen)
                .a("UsoCFDI", "CP01"),
        )
        .child(
            El::new("cfdi:Conceptos").child(
                El::new("cfdi:Concepto")
                    .a("ClaveProdServ", "84111506")
                    .a("Cantidad", "1")
                    .a("ClaveUnidad", "ACT")
                    .a("Descripcion", "Pago")
                    .a("ValorUnitario", "0")
                    .a("Importe", "0")
                    .a("ObjetoImp", "01"),
            ),
        )
        .child(
            El::new("cfdi:Complemento").child(
                El::new("pago20:Pagos")
                    .a("Version", "2.0")
                    .child(totales)
                    .child(pago),
            ),
        );
    document(&root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    #[test]
    fn number_formats() {
        assert_eq!(money(dec!(150000)), "150000.00");
        assert_eq!(money(dec!(0.005)), "0.01");
        assert_eq!(qty(dec!(12.500000)), "12.5");
        assert_eq!(qty(dec!(1)), "1");
        assert_eq!(rate(dec!(0.16)), "0.160000");
    }

    #[test]
    fn escapes_attributes() {
        let s = document(&El::new("x").a("v", "A & B <\"c\">"));
        assert!(s.contains("v=\"A &amp; B &lt;&quot;c&quot;&gt;\""));
    }

    #[test]
    fn prorrata_rounds_half_up() {
        assert_eq!(prorrata(dec!(100), dec!(58), dec!(116)), dec!(50.00));
        assert_eq!(prorrata(dec!(16), dec!(58), dec!(116)), dec!(8.00));
    }
}
