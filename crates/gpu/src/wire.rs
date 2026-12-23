//! Formato binario de los lotes para cruzar a otro proceso.
//!
//! Cada mensaje es una cabecera de 12 bytes y un cuerpo. Los enteros van en
//! orden little-endian y sin relleno.
//!
//! | Bytes | Contenido |
//! |---|---|
//! | 0–3 | `CGPU` |
//! | 4–5 | Versión |
//! | 6–7 | Tipo |
//! | 8–11 | Longitud del cuerpo |
//!
//! La longitud se compara con los límites de su tipo antes de reservar memoria.
//! Los mensajes solo llevan enteros de una operación fija y el diagnóstico del
//! dispositivo. No hay rutas, código ni contenido del documento.
use crate::{
    Capacity, Failure, Info, Invalid, Kind, MAX_ROUNDS, MAX_SAMPLES, Outcome, Policy, Reason,
    Rounds, Startup, Status, Times,
};
use std::io::{self, Read};
use std::sync::Arc;
use std::time::Duration;

/// Cambia si cambia cualquier campo. Las dos partes deben coincidir.
pub const VERSION: u16 = 2;
pub const HEADER: usize = 12;
/// Comienzo de cada mensaje. Permite reconocerlo entre los de otro protocolo
/// que comparta el canal.
pub const MARK: [u8; 4] = *b"CGPU";
/// Bytes de cada texto del diagnóstico.
const TEXT: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tag {
    Prepare = 1,
    Trim,
    Rounds,
    Batch,
    Cancel,
    Status,
    Info,
    Done,
}
impl Tag {
    /// Longitudes que admite el cuerpo.
    fn lengths(self) -> std::ops::RangeInclusive<usize> {
        match self {
            Self::Prepare | Self::Cancel => 4..=4,
            Self::Trim => 0..=0,
            Self::Rounds => 16..=8 + 4 * MAX_ROUNDS,
            Self::Batch => 12..=8 + 4 * MAX_SAMPLES,
            Self::Status => 40..=40,
            Self::Info => 60..=60 + 3 * TEXT,
            Self::Done => 32..=32 + 4 * MAX_SAMPLES,
        }
    }
}

/// Mensaje entre el motor y quien tiene la GPU.
#[derive(Clone, Debug)]
pub enum Message {
    // Del motor al ejecutor.
    Prepare(Policy),
    Trim,
    /// Constantes de los lotes que siguen.
    Rounds {
        id: u32,
        rounds: Arc<Rounds>,
    },
    Batch {
        id: u32,
        rounds: u32,
        states: Vec<u32>,
    },
    Cancel {
        id: u32,
    },
    // Del ejecutor al motor.
    Status(Status),
    Info(Info),
    Done {
        id: u32,
        outcome: Outcome,
    },
}

const REASONS: [Reason; 8] = [
    Reason::Missing,
    Reason::Unvalidated,
    Reason::Limits,
    Reason::Startup,
    Reason::Wrong,
    Reason::Lost,
    Reason::Stuck,
    Reason::Closed,
];
const FAILURES: [Failure; 6] = [
    Failure::Cancelled,
    Failure::Busy,
    Failure::Rejected,
    Failure::Lost,
    Failure::Timeout,
    Failure::Wrong,
];
const KINDS: [Kind; 5] = [
    Kind::Discrete,
    Kind::Integrated,
    Kind::Virtual,
    Kind::Software,
    Kind::Other,
];
fn code<T: PartialEq>(table: &[T], value: T) -> u32 {
    // Todas las variantes están en su tabla, y una prueba lo comprueba.
    table
        .iter()
        .position(|v| *v == value)
        .unwrap_or(table.len()) as u32
}
fn known<T: Copy>(table: &[T], code: u32) -> Result<T, Invalid> {
    table.get(code as usize).copied().ok_or(Invalid("código"))
}

struct Writer(Vec<u8>);
impl Writer {
    fn new(tag: Tag, capacity: usize) -> Self {
        let mut out = Vec::with_capacity(HEADER + capacity);
        out.extend(MARK);
        out.extend(VERSION.to_le_bytes());
        out.extend((tag as u16).to_le_bytes());
        out.extend([0; 4]);
        Self(out)
    }
    fn u32(mut self, v: u32) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn u64(mut self, v: u64) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn time(self, v: Duration) -> Self {
        self.u64(v.as_nanos().min(u64::MAX as u128) as u64)
    }
    fn words(mut self, words: &[u32]) -> Self {
        let from = self.0.len();
        self.0.resize(from + words.len() * 4, 0);
        for (out, v) in self.0[from..].as_chunks_mut().0.iter_mut().zip(words) {
            *out = v.to_le_bytes();
        }
        self
    }
    fn text(self, v: &str) -> Self {
        let mut end = v.len().min(TEXT);
        while !v.is_char_boundary(end) {
            end -= 1;
        }
        let mut out = self.u32(end as u32);
        out.0.extend(&v.as_bytes()[..end]);
        out
    }
    fn finish(mut self) -> Vec<u8> {
        let length = (self.0.len() - HEADER) as u32;
        self.0[8..HEADER].copy_from_slice(&length.to_le_bytes());
        self.0
    }
}
struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], Invalid> {
        let (head, rest) = self.0.split_at_checked(n).ok_or(Invalid("cuerpo"))?;
        self.0 = rest;
        Ok(head)
    }
    fn u32(&mut self) -> Result<u32, Invalid> {
        let b = self.bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u64(&mut self) -> Result<u64, Invalid> {
        let low = self.u32()? as u64;
        Ok(low | (self.u32()? as u64) << 32)
    }
    fn time(&mut self) -> Result<Duration, Invalid> {
        self.u64().map(Duration::from_nanos)
    }
    fn flag(&mut self) -> Result<bool, Invalid> {
        known(&[false, true], self.u32()?)
    }
    /// El resto del cuerpo, que debe tener un número entero de palabras.
    fn words(&mut self) -> Result<Vec<u32>, Invalid> {
        let (words, rest) = std::mem::take(&mut self.0).as_chunks();
        if !rest.is_empty() {
            return Err(Invalid("longitud"));
        }
        Ok(words.iter().map(|w| u32::from_le_bytes(*w)).collect())
    }
    fn text(&mut self) -> Result<String, Invalid> {
        let length = self.u32()? as usize;
        if length > TEXT {
            return Err(Invalid("texto"));
        }
        let text = std::str::from_utf8(self.bytes(length)?).map_err(|_| Invalid("texto"))?;
        Ok(text.into())
    }
}

/// Cabecera comprobada.
#[derive(Clone, Copy, Debug)]
pub struct Header {
    tag: Tag,
    length: usize,
}
impl Header {
    pub fn decode(bytes: &[u8; HEADER]) -> Result<Self, Invalid> {
        if bytes[..4] != MARK {
            return Err(Invalid("firma"));
        }
        let half = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        if half(4) != VERSION {
            return Err(Invalid("versión"));
        }
        let tag = match half(6) {
            1 => Tag::Prepare,
            2 => Tag::Trim,
            3 => Tag::Rounds,
            4 => Tag::Batch,
            5 => Tag::Cancel,
            6 => Tag::Status,
            7 => Tag::Info,
            8 => Tag::Done,
            _ => return Err(Invalid("tipo")),
        };
        let length = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        if !tag.lengths().contains(&length) {
            return Err(Invalid("longitud"));
        }
        Ok(Self { tag, length })
    }
    /// Bytes del cuerpo, dentro de los límites de su tipo.
    pub fn length(&self) -> usize {
        self.length
    }
    pub fn message(&self, body: &[u8]) -> Result<Message, Invalid> {
        if body.len() != self.length {
            return Err(Invalid("longitud"));
        }
        let mut r = Reader(body);
        let message = match self.tag {
            Tag::Prepare => Message::Prepare(known(&[Policy::Validated, Policy::Any], r.u32()?)?),
            Tag::Trim => Message::Trim,
            Tag::Rounds => {
                let (id, modulus) = (r.u32()?, r.u32()?);
                let rounds = Arc::new(Rounds::from_packed(modulus, r.words()?)?);
                Message::Rounds { id, rounds }
            }
            Tag::Batch => Message::Batch {
                id: r.u32()?,
                rounds: r.u32()?,
                states: r.words()?,
            },
            Tag::Cancel => Message::Cancel { id: r.u32()? },
            Tag::Status => {
                let (state, detail) = (r.u32()?, r.u32()?);
                let capacity = Capacity {
                    rate: f64::from_bits(r.u64()?),
                    peak: f64::from_bits(r.u64()?),
                    overhead: r.time()?,
                    samples: r.u32()? as usize,
                    validated: r.flag()?,
                };
                Message::Status(match state {
                    0 => Status::Idle,
                    1 => Status::Starting,
                    2 if capacity.peak.is_finite()
                        && capacity.rate > 0.
                        && capacity.rate <= capacity.peak
                        && (1..=MAX_SAMPLES).contains(&capacity.samples) =>
                    {
                        Status::Ready(capacity)
                    }
                    2 => return Err(Invalid("capacidad")),
                    3 => Status::Off(known(&REASONS, detail)?),
                    _ => return Err(Invalid("estado")),
                })
            }
            Tag::Info => Message::Info(Info {
                vendor: r.u32()?,
                kind: known(&KINDS, r.u32()?)?,
                startup: Startup {
                    instance: r.time()?,
                    adapter: r.time()?,
                    device: r.time()?,
                    program: r.time()?,
                    check: r.time()?,
                },
                name: r.text()?,
                backend: r.text()?,
                driver: r.text()?,
            }),
            Tag::Done => {
                let (id, result) = (r.u32()?, r.u32()?);
                let times = Times {
                    queue: r.time()?,
                    run: r.time()?,
                    longest: r.time()?,
                };
                let outcome = match result {
                    0 => Ok((r.words()?, times)),
                    n => Err(known(&FAILURES, n - 1)?),
                };
                Message::Done { id, outcome }
            }
        };
        // Un resto sin leer indica que las partes no están de acuerdo.
        if r.0.is_empty() {
            Ok(message)
        } else {
            Err(Invalid("longitud"))
        }
    }
}

impl Message {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Self::Prepare(policy) => {
                Writer::new(Tag::Prepare, 4).u32((*policy == Policy::Any).into())
            }
            Self::Trim => Writer::new(Tag::Trim, 0),
            Self::Rounds { id, rounds } => Writer::new(Tag::Rounds, 8 + rounds.len() * 4)
                .u32(*id)
                .u32(rounds.modulus())
                .words(rounds.terms()),
            Self::Batch { id, rounds, states } => Writer::new(Tag::Batch, 8 + states.len() * 4)
                .u32(*id)
                .u32(*rounds)
                .words(states),
            Self::Cancel { id } => Writer::new(Tag::Cancel, 4).u32(*id),
            Self::Status(status) => {
                let (state, detail, capacity) = match *status {
                    Status::Idle => (0, 0, None),
                    Status::Starting => (1, 0, None),
                    Status::Ready(capacity) => (2, 0, Some(capacity)),
                    Status::Off(reason) => (3, code(&REASONS, reason), None),
                };
                Writer::new(Tag::Status, 40)
                    .u32(state)
                    .u32(detail)
                    .u64(capacity.map_or(0, |c| c.rate.to_bits()))
                    .u64(capacity.map_or(0, |c| c.peak.to_bits()))
                    .time(capacity.map_or(Duration::ZERO, |c| c.overhead))
                    .u32(capacity.map_or(0, |c| c.samples as u32))
                    .u32(capacity.is_some_and(|c| c.validated).into())
            }
            Self::Info(info) => Writer::new(Tag::Info, 60 + 3 * TEXT)
                .u32(info.vendor)
                .u32(code(&KINDS, info.kind))
                .time(info.startup.instance)
                .time(info.startup.adapter)
                .time(info.startup.device)
                .time(info.startup.program)
                .time(info.startup.check)
                .text(&info.name)
                .text(&info.backend)
                .text(&info.driver),
            Self::Done { id, outcome } => {
                let (result, times, states) = match outcome {
                    Ok((states, times)) => (0, *times, &states[..]),
                    Err(e) => (1 + code(&FAILURES, *e), Times::default(), &[][..]),
                };
                Writer::new(Tag::Done, 32 + states.len() * 4)
                    .u32(*id)
                    .u32(result)
                    .time(times.queue)
                    .time(times.run)
                    .time(times.longest)
                    .words(states)
            }
        }
        .finish()
    }

    /// Lee un mensaje completo. Tras un error de datos el canal ha perdido la
    /// sincronía y hay que cerrarlo.
    pub fn read(input: &mut impl Read) -> io::Result<Self> {
        let invalid = |e: Invalid| io::Error::new(io::ErrorKind::InvalidData, e);
        let mut header = [0; HEADER];
        input.read_exact(&mut header)?;
        let header = Header::decode(&header).map_err(invalid)?;
        let mut body = vec![0; header.length];
        input.read_exact(&mut body)?;
        header.message(&body).map_err(invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rounds::tests::sample;

    fn messages() -> Vec<Message> {
        let capacity = Capacity {
            rate: 3.25e12,
            peak: 3.5e12,
            overhead: Duration::from_micros(170),
            samples: MAX_SAMPLES,
            validated: true,
        };
        let times = Times {
            queue: Duration::from_nanos(3),
            run: Duration::from_secs(5_000_000),
            longest: Duration::from_millis(8),
        };
        let mut list = vec![
            Message::Prepare(Policy::Validated),
            Message::Prepare(Policy::Any),
            Message::Trim,
            Message::Rounds {
                id: 9,
                rounds: Arc::new(sample(3793, 64)),
            },
            Message::Batch {
                id: u32::MAX,
                rounds: 9,
                states: vec![0, 1 << 16, u32::MAX],
            },
            Message::Cancel { id: 4 },
            Message::Status(Status::Idle),
            Message::Status(Status::Starting),
            Message::Status(Status::Ready(capacity)),
            Message::Done {
                id: 7,
                outcome: Ok((vec![5; 300], times)),
            },
        ];
        list.extend(REASONS.map(|r| Message::Status(Status::Off(r))));
        list.extend(FAILURES.map(|f| Message::Done {
            id: 1,
            outcome: Err(f),
        }));
        list.extend(KINDS.map(|kind| {
            Message::Info(Info {
                name: "Tarjeta ñ".into(),
                // Se recorta sin partir un carácter.
                backend: "€".repeat(100),
                driver: String::new(),
                vendor: 0x10de,
                kind,
                startup: Startup {
                    check: Duration::from_millis(7),
                    ..Startup::default()
                },
            })
        }));
        list
    }

    #[test]
    fn every_message_survives_the_round_trip() {
        for message in messages() {
            let bytes = message.encode();
            let back = Message::read(&mut &bytes[..]).unwrap();
            assert_eq!(back.encode(), bytes);
            if let (Message::Rounds { rounds: a, .. }, Message::Rounds { rounds: b, .. }) =
                (&message, &back)
            {
                assert_eq!((a.modulus(), a.terms()), (b.modulus(), b.terms()));
            } else if let Message::Info(info) = &back {
                assert_eq!((info.name.as_str(), info.backend.len()), ("Tarjeta ñ", 255));
            } else {
                assert_eq!(format!("{message:?}"), format!("{back:?}"));
            }
        }
    }

    #[test]
    fn damaged_messages_are_rejected_before_they_are_stored() {
        let error = |bytes: &[u8]| Message::read(&mut &bytes[..]).unwrap_err();
        for message in messages() {
            let bytes = message.encode();
            // Cualquier corte deja el mensaje incompleto.
            for end in [0, 3, HEADER - 1, HEADER, bytes.len() - 1] {
                if end < bytes.len() {
                    let kind = error(&bytes[..end]).kind();
                    assert_eq!(kind, io::ErrorKind::UnexpectedEof, "{message:?} en {end}");
                }
            }
            for (at, name) in [(0, "firma"), (4, "versión"), (7, "tipo"), (11, "longitud")] {
                let mut bad = bytes.clone();
                bad[at] ^= 0x40;
                assert!(
                    error(&bad).to_string().contains(name),
                    "{message:?} · {name}"
                );
            }
            // Un cuerpo más largo o más corto de lo que anuncia su contenido.
            for change in [-4i32, -1, 1, 4] {
                let mut bad = bytes.clone();
                let length = (bytes.len() as i32 + change).max(HEADER as i32) as usize;
                if length == bytes.len() {
                    continue;
                }
                bad.resize(length, 0);
                let length = (bad.len() - HEADER) as u32;
                bad[8..12].copy_from_slice(&length.to_le_bytes());
                let read = Message::read(&mut &bad[..]);
                // Una lista de palabras más corta o más larga sigue siendo válida.
                let list = matches!(message, Message::Batch { .. })
                    || matches!(&message, Message::Done { outcome: Ok(_), .. });
                assert!(
                    read.is_err() || list && change % 4 == 0,
                    "{message:?} {change}"
                );
            }
        }
        let batch = |n: usize| {
            let mut head = Writer::new(Tag::Batch, 0).finish();
            head[8..12].copy_from_slice(&((8 + 4 * n) as u32).to_le_bytes());
            Header::decode(head[..HEADER].try_into().unwrap()).map(|h| h.length())
        };
        assert_eq!(batch(MAX_SAMPLES), Ok(8 + 4 * MAX_SAMPLES));
        assert_eq!(batch(MAX_SAMPLES + 1), Err(Invalid("longitud")));
        assert_eq!(batch(0), Err(Invalid("longitud")));
    }

    #[test]
    fn invented_values_are_rejected() {
        let body = |message: Message, at: usize, value: u32| {
            let mut bytes = message.encode();
            bytes[HEADER + at..HEADER + at + 4].copy_from_slice(&value.to_le_bytes());
            Message::read(&mut &bytes[..])
                .map(|_| ())
                .unwrap_err()
                .to_string()
        };
        let rounds = || Message::Rounds {
            id: 1,
            rounds: Arc::new(sample(3793, 4)),
        };
        assert!(body(Message::Prepare(Policy::Any), 0, 2).contains("código"));
        assert!(body(rounds(), 4, 15).contains("módulo"));
        assert!(body(rounds(), 8, 3793).contains("constantes"));
        let ready = Status::Ready(Capacity {
            rate: 1.,
            peak: 1.,
            overhead: Duration::ZERO,
            samples: 1,
            validated: false,
        });
        assert!(body(Message::Status(ready), 0, 4).contains("estado"));
        // Velocidades infinitas, o la actual por encima de la mejor.
        for at in [12, 20] {
            assert!(body(Message::Status(ready), at, 0x7ff0_0000).contains("capacidad"));
        }
        assert!(body(Message::Status(ready), 12, 0x4000_0000).contains("capacidad"));
        assert!(body(Message::Status(ready), 32, 0).contains("capacidad"));
        assert!(body(Message::Status(ready), 36, 2).contains("código"));
        let lost = Message::Done {
            id: 1,
            outcome: Err(Failure::Lost),
        };
        assert!(body(lost, 4, 7).contains("código"));
    }
}
