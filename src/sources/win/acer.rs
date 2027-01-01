//! Датчики ноутбуков Acer Predator и Nitro: температура процессора и обороты вентиляторов.
//! Их отдаёт сама прошивка через WMI (root\WMI, класс AcerGamingFunction), тем же путём ходит PredatorSense.
//! Только чтение: вызывается один метод GetGamingSysInfo. Нужны права администратора, драйвер не нужен.
//!
//! Формат взят из драйвера Linux acer-wmi: вход 0x0000 — какие датчики есть (биты 24..39),
//! вход `датчик << 8 | 1` — показание (биты 8..23). Младший байт ответа — код ошибки, 0 значит успех.

use crate::model::{Sensor, SensorKind, Snapshot};
use crate::sources::Source;
use std::time::{Duration, Instant};
use wmi::{IWbemClassWrapper, Variant, WMIConnection};

const CLASS: &str = "AcerGamingFunction";
const METHOD: &str = "GetGamingSysInfo";
const RETRY: Duration = Duration::from_secs(60);
/// Прошивка отвечает не мгновенно, чаще раза в секунду её не спрашиваем
const EVERY: Duration = Duration::from_millis(950);

const CPU_TEMP: u32 = 0x01;
const CPU_FAN: u32 = 0x02;
const SYS_TEMP: u32 = 0x03;
const GPU_FAN: u32 = 0x06;
const GPU_TEMP: u32 = 0x0A;
const ALL: [(u32, &str, &str, SensorKind); 5] = [
    (CPU_TEMP, "cpu_temp", "CPU", SensorKind::Temperature),
    (CPU_FAN, "cpu_fan", "CPU Fan", SensorKind::Fan),
    (SYS_TEMP, "sys_temp", "System", SensorKind::Temperature),
    (GPU_FAN, "gpu_fan", "GPU Fan", SensorKind::Fan),
    (GPU_TEMP, "gpu_temp", "GPU", SensorKind::Temperature),
];

struct Conn {
    wmi: WMIConnection,
    path: String,
    input: IWbemClassWrapper,
    field: String,
    supported: u32,
}

impl Conn {
    fn open() -> Result<Conn, String> {
        let e = |what: &str, e: wmi::WMIError| format!("Acer: {what}: {e}");
        let wmi = WMIConnection::with_namespace_path("ROOT\\WMI").map_err(|x| e("нет доступа к WMI", x))?;
        let class = wmi.get_object(CLASS).map_err(|_| "Acer: прошивка не отдаёт датчики".to_string())?;
        let input = class.get_method(METHOD).map_err(|x| e("нет метода", x))?.ok_or("Acer: у метода нет входа")?;
        let field = input.list_properties().map_err(|x| e("вход метода", x))?.into_iter().next().ok_or("Acer: у метода нет входа")?;
        let path = wmi
            .exec_query(format!("SELECT * FROM {CLASS}"))
            .map_err(|x| e("список устройств", x))?
            .next()
            .ok_or("Acer: нужны права администратора")?
            .map_err(|_| "Acer: нужны права администратора".to_string())?
            .path()
            .map_err(|x| e("путь устройства", x))?;
        let mut c = Conn { wmi, path, input, field, supported: 0 };
        c.supported = supported(c.call(0)?);
        if c.supported == 0 {
            return Err("Acer: прошивка не назвала ни одного датчика".into());
        }
        Ok(c)
    }

    fn call(&self, arg: u32) -> Result<u64, String> {
        let input = self.input.spawn_instance().map_err(|e| format!("Acer: {e}"))?;
        if input.put_property(&self.field, Variant::UI4(arg)).is_err() {
            input.put_property(&self.field, Variant::UI8(arg as u64)).map_err(|e| format!("Acer: {e}"))?;
        }
        let out = self.wmi.exec_method(&self.path, METHOD, Some(&input)).map_err(|e| format!("Acer: {e}"))?.ok_or("Acer: пустой ответ")?;
        let names = out.list_properties().map_err(|e| format!("Acer: {e}"))?;
        let name = names.iter().find(|n| *n != "ReturnValue").ok_or("Acer: пустой ответ")?;
        number(&out.get_property(name).map_err(|e| format!("Acer: {e}"))?).ok_or_else(|| "Acer: непонятный ответ".to_string())
    }
}

fn number(v: &Variant) -> Option<u64> {
    Some(match v {
        Variant::UI1(n) => *n as u64,
        Variant::UI2(n) => *n as u64,
        Variant::UI4(n) => *n as u64,
        Variant::UI8(n) => *n,
        Variant::I4(n) => *n as u32 as u64,
        Variant::I8(n) => *n as u64,
        Variant::String(s) => s.parse().ok()?,
        _ => return None,
    })
}

fn supported(out: u64) -> u32 {
    if out & 0xFF != 0 { 0 } else { (out >> 24 & 0xFFFF) as u32 }
}

fn reading(id: u32, kind: SensorKind, out: u64) -> Option<f32> {
    if out & 0xFF != 0 {
        return None;
    }
    let v = (out >> 8 & 0xFFFF) as u32;
    let ok = match kind {
        SensorKind::Temperature => (1..=125).contains(&v),
        _ => v < 20_000,
    };
    (ok && id > 0).then_some(v as f32)
}

pub struct AcerSource {
    conn: Option<Conn>,
    next_try: Option<Instant>,
    last_err: String,
    last: Option<Instant>,
    values: Vec<(u32, f32)>,
}

pub fn create() -> Box<dyn Source> {
    Box::new(AcerSource { conn: None, next_try: None, last_err: String::new(), last: None, values: Vec::new() })
}

impl Source for AcerSource {
    fn name(&self) -> &'static str {
        "Acer"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        let maker = format!("{} {}", snap.system.product, snap.system.board).to_lowercase();
        if !maker.contains("acer") && !maker.contains("predator") && !maker.contains("nitro") {
            return Err("только для ноутбуков Acer".into());
        }
        if self.conn.is_none() {
            if self.next_try.is_some_and(|t| Instant::now() < t) {
                return Err(self.last_err.clone());
            }
            match Conn::open() {
                Ok(c) => self.conn = Some(c),
                Err(e) => {
                    self.next_try = Some(Instant::now() + RETRY);
                    self.last_err = e.clone();
                    return Err(e);
                }
            }
        }
        let Some(c) = &self.conn else { return Err(self.last_err.clone()) };
        if self.last.is_none_or(|t| t.elapsed() >= EVERY) {
            self.last = Some(Instant::now());
            self.values.clear();
            for (id, _, _, kind) in ALL {
                if c.supported & (1 << (id - 1)) == 0 {
                    continue;
                }
                match c.call(id << 8 | 1) {
                    Ok(out) => self.values.extend(reading(id, kind, out).map(|v| (id, v))),
                    Err(e) => {
                        self.conn = None;
                        self.next_try = Some(Instant::now() + RETRY);
                        self.last_err = e.clone();
                        return Err(e);
                    }
                }
            }
        }
        let get = |id: u32| self.values.iter().find(|v| v.0 == id).map(|v| v.1);
        for (id, key, name, kind) in ALL {
            if let Some(value) = get(id) {
                snap.sensors.push(Sensor { id: format!("acer:{key}"), hardware: "Acer".into(), name: name.into(), kind, value, min: None, max: None, source: "Acer".into() });
            }
        }
        snap.cpu.package_temp = snap.cpu.package_temp.or(get(CPU_TEMP));
        snap.cpu.fan_rpm = snap.cpu.fan_rpm.or(get(CPU_FAN).map(|v| v as u32));
        if let Some(g) = snap.gpus.iter_mut().find(|g| g.name.contains("NVIDIA") || g.name.contains("GeForce") || g.name.contains("RTX")) {
            g.fan_rpm = g.fan_rpm.or(get(GPU_FAN).map(|v| v as u32));
            g.temp = g.temp.or(get(GPU_TEMP));
        }
        Ok(format!("{} показаний", self.values.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        assert_eq!(supported(0x0000_0223_0000_0000 >> 8), 0x0223);
        assert_eq!(supported(0x01), 0);
        assert_eq!(reading(CPU_TEMP, SensorKind::Temperature, 62 << 8), Some(62.0));
        assert_eq!(reading(CPU_TEMP, SensorKind::Temperature, 0), None);
        assert_eq!(reading(CPU_TEMP, SensorKind::Temperature, 62 << 8 | 1), None);
        assert_eq!(reading(CPU_FAN, SensorKind::Fan, 0), Some(0.0));
        assert_eq!(reading(CPU_FAN, SensorKind::Fan, 2450 << 8), Some(2450.0));
        assert_eq!(number(&Variant::String("15872".into())), Some(15872));
    }

    #[test]
    fn other_laptops_are_left_alone() {
        let mut s = create();
        let mut snap = Snapshot::default();
        assert!(s.refresh(&mut snap).is_err());
        snap.system.product = "Acer Predator PHN16-73".into();
        let r = s.refresh(&mut snap);
        println!("{r:?}");
        assert!(r.is_err() || !snap.sensors.is_empty());
    }
}
