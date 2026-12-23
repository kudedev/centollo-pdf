//! Contrato entre el motor y quien calcula los lotes.
//!
//! El motor nunca espera a un ejecutor. Le entrega lotes, sigue trabajando en
//! la CPU y usa cada respuesta si llega a tiempo.
use crate::Rounds;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Muestras independientes que recorren las mismas rondas.
pub struct Batch {
    pub rounds: Arc<Rounds>,
    /// Un par de registros por muestra, según `pack`.
    pub states: Vec<u32>,
    /// El dibujo que lo pidió ya no lo necesita.
    pub cancel: Arc<AtomicBool>,
    /// Reserva de memoria de quien lo pidió. Se suelta con el lote, cuando el
    /// dispositivo ya no usa sus búferes, aunque la respuesta llegue antes.
    pub lease: Option<Box<dyn Send>>,
}
impl Batch {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    /// Trabajo del lote en rondas por muestra.
    pub fn work(&self) -> f64 {
        self.states.len() as f64 * self.rounds.len() as f64
    }
}

/// Reloj de un lote dentro del ejecutor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Times {
    /// Espera hasta que empezó.
    pub queue: Duration,
    /// Subida, cálculo y lectura de vuelta.
    pub run: Duration,
    /// Envío más largo, que es lo que puede retrasar a quien comparta la GPU.
    pub longest: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Cancelled,
    /// El ejecutor no acepta más lotes por ahora.
    Busy,
    /// El lote supera sus límites.
    Rejected,
    /// El dispositivo o su proceso han dejado de estar disponibles.
    Lost,
    Timeout,
    /// La respuesta no cumple la operación.
    Wrong,
}
pub type Outcome = Result<(Vec<u32>, Times), Failure>;

/// Vía de vuelta de un lote. Responde una sola vez. Si se descarta sin
/// respuesta, quien espera recibe la pérdida del ejecutor.
pub struct Reply(Option<Box<dyn FnOnce(Outcome) + Send>>);
impl Reply {
    pub fn new(send: impl FnOnce(Outcome) + Send + 'static) -> Self {
        Self(Some(Box::new(send)))
    }
    pub fn send(mut self, outcome: Outcome) {
        if let Some(send) = self.0.take() {
            send(outcome)
        }
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        if let Some(send) = self.0.take() {
            send(Err(Failure::Lost))
        }
    }
}
impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Reply")
    }
}

/// Qué dispositivos puede arrancar una petición.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    /// Solo combinaciones con una medición que justifique su uso.
    Validated,
    /// Cualquier GPU compatible, para medirla o porque el usuario la prefiere.
    Any,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Discrete,
    Integrated,
    Virtual,
    Software,
    Other,
}
/// Reloj de cada paso del arranque.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Startup {
    /// Cargar los controladores.
    pub instance: Duration,
    /// Enumerar y elegir el adaptador.
    pub adapter: Duration,
    pub device: Duration,
    /// Traducir y compilar el programa.
    pub program: Duration,
    /// Comparar con la CPU y medir la velocidad.
    pub check: Duration,
}
impl Startup {
    pub fn total(&self) -> Duration {
        self.instance + self.adapter + self.device + self.program + self.check
    }
}

/// Dispositivo elegido, para el diagnóstico.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub name: String,
    pub backend: String,
    pub driver: String,
    pub vendor: u32,
    pub kind: Kind,
    pub startup: Startup,
}

/// Lo que cabe esperar de un ejecutor listo. Se actualiza con cada lote.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Capacity {
    /// Rondas por muestra que completa en un segundo, con sus esperas.
    pub rate: f64,
    /// La mayor velocidad observada. Una espera ajena rebaja la anterior, pero
    /// no esta, que sirve para elegir el tamaño de los lotes.
    pub peak: f64,
    /// Coste fijo de un lote, por pequeño que sea.
    pub overhead: Duration,
    /// Muestras que admite cada lote.
    pub samples: usize,
    /// La combinación de dispositivo y operación está validada.
    pub validated: bool,
}
impl Capacity {
    pub fn estimate(&self, work: f64) -> Duration {
        self.overhead + Duration::from_secs_f64((work / self.rate.max(1.)).min(1e6))
    }
}

/// Motivo por el que un ejecutor no está disponible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// No hay ninguna GPU compatible.
    Missing,
    /// La hay, pero esta combinación todavía no se ha validado.
    Unvalidated,
    /// Sus límites no alcanzan para la operación.
    Limits,
    /// No se pudo preparar.
    Startup,
    /// Devolvió un resultado distinto del de la CPU.
    Wrong,
    /// Se perdió o falló durante el trabajo.
    Lost,
    /// Dejó de responder.
    Stuck,
    /// El anfitrión lo ha cerrado.
    Closed,
}
impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "sin GPU compatible",
            Self::Unvalidated => "GPU sin validar",
            Self::Limits => "límites insuficientes",
            Self::Startup => "no se pudo iniciar",
            Self::Wrong => "resultado incorrecto",
            Self::Lost => "dispositivo perdido",
            Self::Stuck => "sin respuesta",
            Self::Closed => "cerrado",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    /// Todavía no se ha pedido. No ha consumido recursos.
    Idle,
    Starting,
    Ready(Capacity),
    Off(Reason),
}

/// Quien calcula los lotes. Ninguna función puede bloquear a quien la llama.
///
/// Quien recibe una respuesta puede volver a consultar al ejecutor en ese mismo
/// momento. Hay que responder sin ningún cerrojo propio tomado, también desde
/// `submit` y `discard`.
pub trait Executor: Send + Sync {
    /// Empieza a prepararse en segundo plano. Se puede repetir.
    fn prepare(&self, policy: Policy);
    fn status(&self) -> Status;
    /// Acepta un lote y responde una vez, también si falla o se cancela.
    fn submit(&self, batch: Batch, reply: Reply);
    /// Dispositivo efectivo, cuando se conoce.
    fn info(&self) -> Option<Info> {
        None
    }
    /// Libera la memoria que no esté usando un lote en curso.
    fn trim(&self) {}
    /// Avisa de que algún lote aceptado se ha cancelado. Hace falta si el
    /// ejecutor no puede ver la marca, por ejemplo desde otro proceso.
    fn discard(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn every_reply_is_heard_exactly_once() {
        let (tx, rx) = mpsc::channel();
        let reply = |tx: &mpsc::Sender<Outcome>| {
            let tx = tx.clone();
            Reply::new(move |r| tx.send(r).unwrap())
        };
        reply(&tx).send(Ok((vec![7], Times::default())));
        reply(&tx).send(Err(Failure::Busy));
        drop(reply(&tx));
        drop(tx);
        assert_eq!(rx.recv().unwrap(), Ok((vec![7], Times::default())));
        assert_eq!(rx.recv().unwrap(), Err(Failure::Busy));
        assert_eq!(rx.recv().unwrap(), Err(Failure::Lost));
        assert!(rx.recv().is_err());
    }
}
