//! Catálogos SAT mínimos para capturar un CFDI 4.0 de ingreso.
//!
//! Las reglas de compatibilidad (régimen ↔ tipo de persona, UsoCFDI ↔
//! régimen, FormaPago) son las MISMAS que aplican las funciones
//! `mh.sat_*_ok` de `migrations/007_invoicing.sql`; una prueba recorre
//! todas las combinaciones y compara ambas implementaciones.
//!
//! Pendiente: catálogos completos c_ClaveProdServ y c_ClaveUnidad (hoy solo
//! se valida el formato de esas claves).

use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Entry {
    pub code: &'static str,
    pub label: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Regimen {
    pub code: &'static str,
    pub label: &'static str,
    pub moral: bool,
    pub fisica: bool,
}

pub const REGIMENES: &[Regimen] = &[
    r("601", "General de Ley Personas Morales", true, false),
    r(
        "603",
        "Personas Morales con Fines no Lucrativos",
        true,
        false,
    ),
    r(
        "605",
        "Sueldos y Salarios e Ingresos Asimilados a Salarios",
        false,
        true,
    ),
    r("606", "Arrendamiento", false, true),
    r(
        "607",
        "Régimen de Enajenación o Adquisición de Bienes",
        false,
        true,
    ),
    r("608", "Demás ingresos", false, true),
    r(
        "610",
        "Residentes en el Extranjero sin Establecimiento Permanente en México",
        true,
        true,
    ),
    r(
        "611",
        "Ingresos por Dividendos (socios y accionistas)",
        false,
        true,
    ),
    r(
        "612",
        "Personas Físicas con Actividades Empresariales y Profesionales",
        false,
        true,
    ),
    r("614", "Ingresos por intereses", false, true),
    r(
        "615",
        "Régimen de los ingresos por obtención de premios",
        false,
        true,
    ),
    r("616", "Sin obligaciones fiscales", false, true),
    r(
        "620",
        "Sociedades Cooperativas de Producción que optan por diferir sus ingresos",
        true,
        false,
    ),
    r("621", "Incorporación Fiscal", false, true),
    r(
        "622",
        "Actividades Agrícolas, Ganaderas, Silvícolas y Pesqueras",
        true,
        false,
    ),
    r("623", "Opcional para Grupos de Sociedades", true, false),
    r("624", "Coordinados", true, false),
    r(
        "625",
        "Actividades Empresariales con ingresos a través de Plataformas Tecnológicas",
        false,
        true,
    ),
    r("626", "Régimen Simplificado de Confianza", true, true),
    r("628", "Hidrocarburos", true, false),
    r(
        "629",
        "De los Regímenes Fiscales Preferentes y de las Empresas Multinacionales",
        false,
        true,
    ),
    r(
        "630",
        "Enajenación de acciones en bolsa de valores",
        false,
        true,
    ),
];

const fn r(code: &'static str, label: &'static str, moral: bool, fisica: bool) -> Regimen {
    Regimen {
        code,
        label,
        moral,
        fisica,
    }
}

const fn e(code: &'static str, label: &'static str) -> Entry {
    Entry { code, label }
}

pub const USOS: &[Entry] = &[
    e("G01", "Adquisición de mercancías"),
    e("G02", "Devoluciones, descuentos o bonificaciones"),
    e("G03", "Gastos en general"),
    e("I01", "Construcciones"),
    e("I02", "Mobiliario y equipo de oficina por inversiones"),
    e("I03", "Equipo de transporte"),
    e("I04", "Equipo de cómputo y accesorios"),
    e("I05", "Dados, troqueles, moldes, matrices y herramental"),
    e("I06", "Comunicaciones telefónicas"),
    e("I07", "Comunicaciones satelitales"),
    e("I08", "Otra maquinaria y equipo"),
    e("D01", "Honorarios médicos, dentales y gastos hospitalarios"),
    e("D02", "Gastos médicos por incapacidad o discapacidad"),
    e("D03", "Gastos funerales"),
    e("D04", "Donativos"),
    e(
        "D05",
        "Intereses reales pagados por créditos hipotecarios (casa habitación)",
    ),
    e("D06", "Aportaciones voluntarias al SAR"),
    e("D07", "Primas por seguros de gastos médicos"),
    e("D08", "Gastos de transportación escolar obligatoria"),
    e(
        "D09",
        "Depósitos en cuentas para el ahorro, primas con base en planes de pensiones",
    ),
    e("D10", "Pagos por servicios educativos (colegiaturas)"),
    e("S01", "Sin efectos fiscales"),
    e("CP01", "Pagos"),
];

pub const FORMAS_PAGO: &[Entry] = &[
    e("01", "Efectivo"),
    e("02", "Cheque nominativo"),
    e("03", "Transferencia electrónica de fondos"),
    e("04", "Tarjeta de crédito"),
    e("05", "Monedero electrónico"),
    e("06", "Dinero electrónico"),
    e("08", "Vales de despensa"),
    e("12", "Dación en pago"),
    e("13", "Pago por subrogación"),
    e("14", "Pago por consignación"),
    e("15", "Condonación"),
    e("17", "Compensación"),
    e("23", "Novación"),
    e("24", "Confusión"),
    e("25", "Remisión de deuda"),
    e("26", "Prescripción o caducidad"),
    e("27", "A satisfacción del acreedor"),
    e("28", "Tarjeta de débito"),
    e("29", "Tarjeta de servicios"),
    e("30", "Aplicación de anticipos"),
    e("31", "Intermediario pagos"),
    e("99", "Por definir"),
];

pub const METODOS_PAGO: &[Entry] = &[
    e("PUE", "Pago en una sola exhibición"),
    e("PPD", "Pago en parcialidades o diferido"),
];

pub const MOTIVOS_CANCELACION: &[Entry] = &[
    e("01", "Comprobante emitido con errores con relación"),
    e("02", "Comprobante emitido con errores sin relación"),
    e("03", "No se llevó a cabo la operación"),
    e(
        "04",
        "Operación nominativa relacionada en una factura global",
    ),
];

pub const OBJETO_IMP: &[Entry] = &[
    e("01", "No objeto de impuesto"),
    e("02", "Sí objeto de impuesto"),
];

/// Retenciones de IVA admitidas por partida.
pub const RETENCIONES_IVA: &[Entry] = &[
    e("0", "Sin retención"),
    e("0.06", "6 % (art. 1-A fr. IV LIVA)"),
    e("0.106667", "2/3 partes del IVA (10.6667 %)"),
];

/// Régimen válido para el tipo de persona (RFC de 12 = moral, 13 = física).
pub fn regimen_ok(rfc: &str, regimen: &str) -> bool {
    let Some(reg) = REGIMENES.iter().find(|x| x.code == regimen) else {
        return false;
    };
    match rfc.chars().count() {
        12 => reg.moral,
        13 => reg.fisica,
        _ => false,
    }
}

const USO_EMPRESARIAL: &[&str] = &[
    "601", "603", "606", "612", "620", "621", "622", "623", "624", "625", "626",
];
const USO_DEDUCCIONES: &[&str] = &[
    "605", "606", "607", "608", "611", "612", "614", "615", "625",
];
const USO_SIN_EFECTOS: &[&str] = &[
    "601", "603", "605", "606", "607", "608", "610", "611", "612", "614", "615", "616", "620",
    "621", "622", "623", "624", "625", "626",
];

/// UsoCFDI permitido para el régimen del receptor.
pub fn uso_ok(regimen: &str, uso: &str) -> bool {
    let allowed: &[&str] = match uso {
        "G01" | "G02" | "G03" | "I01" | "I02" | "I03" | "I04" | "I05" | "I06" | "I07" | "I08" => {
            USO_EMPRESARIAL
        }
        "D01" | "D02" | "D03" | "D04" | "D05" | "D06" | "D07" | "D08" | "D09" | "D10" => {
            USO_DEDUCCIONES
        }
        "S01" | "CP01" => USO_SIN_EFECTOS,
        _ => return false,
    };
    allowed.contains(&regimen)
}

pub fn forma_pago_ok(f: &str) -> bool {
    FORMAS_PAGO.iter().any(|x| x.code == f)
}

#[derive(Debug, Serialize)]
pub struct UsoConRegimenes {
    pub code: &'static str,
    pub label: &'static str,
    pub regimenes: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct Catalogs {
    pub regimenes: &'static [Regimen],
    pub usos: Vec<UsoConRegimenes>,
    pub formas_pago: &'static [Entry],
    pub metodos_pago: &'static [Entry],
    pub motivos_cancelacion: &'static [Entry],
    pub objeto_imp: &'static [Entry],
    pub retenciones_iva: &'static [Entry],
    /// Leyenda para la interfaz: qué falta para que el CFDI tenga validez.
    pub pendiente: &'static str,
}

pub fn catalogs() -> Catalogs {
    Catalogs {
        regimenes: REGIMENES,
        usos: USOS
            .iter()
            .map(|u| UsoConRegimenes {
                code: u.code,
                label: u.label,
                regimenes: REGIMENES
                    .iter()
                    .filter(|r| uso_ok(r.code, u.code))
                    .map(|r| r.code)
                    .collect(),
            })
            .collect(),
        formas_pago: FORMAS_PAGO,
        metodos_pago: METODOS_PAGO,
        motivos_cancelacion: MOTIVOS_CANCELACION,
        objeto_imp: OBJETO_IMP,
        retenciones_iva: RETENCIONES_IVA,
        pendiente: "Claves de producto y unidad validadas solo en formato; falta cargar los catálogos completos del SAT.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regimen_depends_on_person_kind() {
        assert!(regimen_ok("CFI010101AB1", "601"));
        assert!(!regimen_ok("CFI010101AB1", "612"));
        assert!(regimen_ok("GOVM900215XY9", "612"));
        assert!(regimen_ok("GOVM900215XY9", "626"));
        assert!(regimen_ok("CFI010101AB1", "626"));
        assert!(!regimen_ok("CFI010101AB1", "999"));
    }

    #[test]
    fn uso_matches_regimen() {
        assert!(uso_ok("601", "G03"));
        assert!(uso_ok("601", "I01"));
        assert!(!uso_ok("601", "D01"));
        assert!(uso_ok("612", "D01"));
        assert!(uso_ok("616", "S01"));
        assert!(!uso_ok("616", "G03"));
        assert!(!uso_ok("601", "ZZZ"));
    }
}
