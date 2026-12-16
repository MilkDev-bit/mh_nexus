//! Timbrado y cancelación ante un PAC.
//!
//! Hoy solo existe el modo **simulado**: no firma, no contacta al SAT, y el
//! UUID que devuelve es ficticio. Cada comprobante queda marcado
//! (`stamp_mode = 'simulado'`) y el XML lleva un comentario que lo dice.
//! Conectar un PAC real exige un contrato con el PAC y el CSD de cada razón
//! social, que se cargan en la bóveda del PAC (nunca en este repositorio ni
//! en conversaciones con asistentes).

use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pac {
    Simulated,
}

#[derive(Debug)]
pub enum PacError {
    Rejected(String),
}

impl std::fmt::Display for PacError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(m) => write!(f, "el PAC rechazó el comprobante: {m}"),
        }
    }
}

impl std::error::Error for PacError {}

pub struct Stamp {
    pub uuid: Uuid,
    pub xml: String,
    pub mode: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelOutcome {
    Cancelled,
    /// El receptor debe aceptar (hasta 3 días hábiles, o aceptación tácita).
    PendingAcceptance,
}

pub struct CancelRequest<'a> {
    pub emisor_rfc: &'a str,
    pub uuid: Uuid,
    pub motivo: &'a str,
    pub folio_sustitucion: Option<Uuid>,
}

pub const SIMULATION_NOTICE: &str = "SIMULACION MH Nexus: sin sello digital ni timbre fiscal del SAT. UUID ficticio. Sin validez fiscal.";

impl Pac {
    /// Lee `MH_PAC_MODE`. Sin valor: sin PAC (timbrar responde 503).
    pub fn from_mode(v: Option<&str>) -> Result<Option<Self>, String> {
        match v.map(str::trim) {
            None | Some("") => Ok(None),
            Some("simulado") => Ok(Some(Self::Simulated)),
            Some(other) => Err(format!(
                "MH_PAC_MODE={other} no soportado (solo 'simulado'; el PAC real aún no está integrado)"
            )),
        }
    }

    pub fn mode(&self) -> &'static str {
        match self {
            Self::Simulated => "simulado",
        }
    }

    pub async fn stamp(&self, unsigned_xml: &str) -> Result<Stamp, PacError> {
        match self {
            Self::Simulated => {
                let uuid = Uuid::new_v4();
                // El comentario va tras la declaración XML, antes del nodo raíz.
                let (decl, body) = unsigned_xml
                    .split_once('\n')
                    .ok_or_else(|| PacError::Rejected("XML vacío".into()))?;
                let xml = format!(
                    "{decl}\n<!-- {SIMULATION_NOTICE} UUID {} -->\n{body}",
                    uuid.to_string().to_uppercase()
                );
                Ok(Stamp {
                    uuid,
                    xml,
                    mode: "simulado",
                })
            }
        }
    }

    pub async fn cancel(&self, req: CancelRequest<'_>) -> Result<CancelOutcome, PacError> {
        match self {
            // La simulación no modela la aceptación del receptor: cancela de inmediato.
            Self::Simulated => {
                if req.motivo == "01" && req.folio_sustitucion.is_none() {
                    return Err(PacError::Rejected(
                        "motivo 01 sin folio de sustitución".into(),
                    ));
                }
                let _ = (req.emisor_rfc, req.uuid);
                Ok(CancelOutcome::Cancelled)
            }
        }
    }
}
