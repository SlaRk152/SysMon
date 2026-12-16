//! Чистая часть Super I/O: таблица чипов, раскладка регистров, формулы пересчёта.
//! Без обращения к ОС и без зависимостей — тестируется где угодно
//! (`rustc --edition 2021 --test calc.rs`).
//!
//! Portions derived from LibreHardwareMonitor (MPL-2.0), files
//! LibreHardwareMonitorLib/Hardware/Motherboard/Lpc/{LpcIO.cs, Nct677X.cs, IT87XX.cs, Chip.cs} and
//! LibreHardwareMonitorLib/Hardware/Motherboard/SuperIOHardware.cs: chip ID table, register addresses,
//! conversion formulas, internal voltage divider factors. Source: github.com/LibreHardwareMonitor.
//! This file is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the MPL was
//! not distributed with this file, You can obtain one at http://mozilla.org/MPL/2.0/.

// ---------- Чипы ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Chip {
    // Nuvoton, классический банковый доступ (индекс/данные, банк в регистре 0x4E)
    Nct6779D,
    Nct6791D,
    Nct6792D,
    Nct6792DA,
    Nct6793D,
    Nct6795D,
    Nct6796D,
    Nct6796DR,
    Nct6797D,
    Nct6798D,
    Nct6799D,
    // Nuvoton eSIO (страничный доступ через base+4)
    Nct6683D,
    Nct6686D,
    Nct6687D,
    // ITE
    It8665E,
    It8686E,
    It8688E,
    It8689E,
    It8792E,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// NCT6779D/NCT679xD: 16 напряжений 0x480.., 13-битные счётчики оборотов, температуры с выбором источника.
    NuvotonBanked,
    /// NCT6683D/NCT6686D/NCT6687D: страницы EC-пространства, 16-битные обороты.
    NuvotonEsio,
    Ite,
}

impl Chip {
    pub fn name(self) -> &'static str {
        match self {
            Chip::Nct6779D => "Nuvoton NCT6779D",
            Chip::Nct6791D => "Nuvoton NCT6791D",
            Chip::Nct6792D => "Nuvoton NCT6792D",
            Chip::Nct6792DA => "Nuvoton NCT6792D-A",
            Chip::Nct6793D => "Nuvoton NCT6793D",
            Chip::Nct6795D => "Nuvoton NCT6795D",
            Chip::Nct6796D => "Nuvoton NCT6796D",
            Chip::Nct6796DR => "Nuvoton NCT6796D-R",
            Chip::Nct6797D => "Nuvoton NCT6797D",
            Chip::Nct6798D => "Nuvoton NCT6798D",
            Chip::Nct6799D => "Nuvoton NCT6799D",
            Chip::Nct6683D => "Nuvoton NCT6683D",
            Chip::Nct6686D => "Nuvoton NCT6686D",
            Chip::Nct6687D => "Nuvoton NCT6687D",
            Chip::It8665E => "ITE IT8665E",
            Chip::It8686E => "ITE IT8686E",
            Chip::It8688E => "ITE IT8688E",
            Chip::It8689E => "ITE IT8689E",
            // Один и тот же ID 0x8733 у IT8791E, IT8792E и IT8795E.
            Chip::It8792E => "ITE IT8791E/IT8792E/IT8795E",
        }
    }

    /// Короткое имя для id датчиков: "nct6798d", "it8686e".
    pub fn key(self) -> &'static str {
        match self {
            Chip::Nct6779D => "nct6779d",
            Chip::Nct6791D => "nct6791d",
            Chip::Nct6792D => "nct6792d",
            Chip::Nct6792DA => "nct6792da",
            Chip::Nct6793D => "nct6793d",
            Chip::Nct6795D => "nct6795d",
            Chip::Nct6796D => "nct6796d",
            Chip::Nct6796DR => "nct6796dr",
            Chip::Nct6797D => "nct6797d",
            Chip::Nct6798D => "nct6798d",
            Chip::Nct6799D => "nct6799d",
            Chip::Nct6683D => "nct6683d",
            Chip::Nct6686D => "nct6686d",
            Chip::Nct6687D => "nct6687d",
            Chip::It8665E => "it8665e",
            Chip::It8686E => "it8686e",
            Chip::It8688E => "it8688e",
            Chip::It8689E => "it8689e",
            Chip::It8792E => "it8792e",
        }
    }

    pub fn family(self) -> Family {
        match self {
            Chip::Nct6683D | Chip::Nct6686D | Chip::Nct6687D => Family::NuvotonEsio,
            Chip::It8665E | Chip::It8686E | Chip::It8688E | Chip::It8689E | Chip::It8792E => Family::Ite,
            _ => Family::NuvotonBanked,
        }
    }

    /// Чипы NCT679x с битом блокировки пространства ввода-вывода монитора (CR 0x28, бит 4).
    /// Мы этот бит только читаем (LHM его сбрасывает; мы не пишем в конфигурацию).
    pub fn has_io_space_lock(self) -> bool {
        matches!(
            self,
            Chip::Nct6791D
                | Chip::Nct6792D
                | Chip::Nct6792DA
                | Chip::Nct6793D
                | Chip::Nct6795D
                | Chip::Nct6796D
                | Chip::Nct6796DR
                | Chip::Nct6797D
                | Chip::Nct6798D
                | Chip::Nct6799D
        )
    }
}

/// Чип Winbond/Nuvoton по регистрам 0x20 (ID) и 0x21 (ревизия) конфигурационного пространства.
/// Доски с особыми вариантами (NCT6796D-S, NCT5585D, NCT6687D-R по модели платы) не различаем.
pub fn nuvoton_chip(id: u8, revision: u8) -> Option<Chip> {
    Some(match (id, revision) {
        (0xC5, r) if r & 0xF0 == 0x60 => Chip::Nct6779D,
        (0xC7, 0x32) => Chip::Nct6683D,
        (0xC8, 0x03) => Chip::Nct6791D,
        (0xC9, 0x11) => Chip::Nct6792D,
        (0xC9, 0x13) => Chip::Nct6792DA,
        (0xD1, 0x21) => Chip::Nct6793D,
        (0xD3, 0x52) => Chip::Nct6795D,
        (0xD4, 0x23) => Chip::Nct6796D,
        (0xD4, 0x2A) => Chip::Nct6796DR,
        (0xD4, 0x51) => Chip::Nct6797D,
        (0xD4, 0x2B) => Chip::Nct6798D,
        (0xD4, 0x40) | (0xD4, 0x41) => Chip::Nct6686D,
        (0xD5, 0x92) => Chip::Nct6687D,
        (0xD8, 0x02) => Chip::Nct6799D,
        _ => return None,
    })
}

/// Чип ITE по 16-битному ID (регистры 0x20–0x21).
pub fn ite_chip(id: u16) -> Option<Chip> {
    Some(match id {
        0x8665 => Chip::It8665E,
        0x8686 => Chip::It8686E,
        0x8688 => Chip::It8688E,
        0x8689 => Chip::It8689E,
        0x8733 => Chip::It8792E,
        _ => return None,
    })
}

/// Базовый адрес монитора годен: не в первых 256 портах и выровнен на 8.
pub fn valid_base(addr: u16) -> bool {
    addr >= 0x100 && addr & 0xF007 == 0
}

/// Нормализация адреса из регистров 0x60/0x61: некоторые прошивки оставляют младшие биты
/// (адрес уже со смещением 5 или мусор) — чип всё равно декодирует блок из 8 портов целиком.
pub fn normalize_base(addr: u16) -> u16 {
    addr & 0xFFF8
}

// ---------- Общие формулы ----------

/// Обороты по 13-битному счётчику Nuvoton (регистры 0x4B0.., старший байт + младшие 5 бит).
/// None — показание вне диапазона (не верить), Some(0) — вентилятор стоит/не подключён.
pub fn nuvoton_fan13(high: u8, low: u8) -> Option<f32> {
    const MAX_COUNT: u32 = 0x1FFF;
    const MIN_COUNT: u32 = 0x15;
    let count = (u32::from(high) << 5) | (u32::from(low) & 0x1F);
    if count >= MAX_COUNT {
        Some(0.0)
    } else if count >= MIN_COUNT {
        Some(1.35e6 / count as f32)
    } else {
        None
    }
}

/// Обороты по 16-битному счётчику ITE (делитель фиксирован, 2 импульса на оборот).
pub fn ite_fan16(count: u16) -> Option<f32> {
    if count <= 0x3F {
        None
    } else if count == 0xFFFF {
        Some(0.0)
    } else {
        Some(1.35e6 / (f32::from(count) * 2.0))
    }
}

/// Обороты eSIO (NCT668x): регистр уже содержит RPM.
pub fn esio_fan(high: u8, low: u8) -> Option<f32> {
    let rpm = (u16::from(high) << 8) | u16::from(low);
    // 0xFFFF и запредельные значения — мусор/отсутствие датчика.
    (rpm < 30_000).then_some(f32::from(rpm))
}

/// Напряжение Nuvoton NCT677x/679x: 8 мВ на единицу АЦП, умноженное на делитель входа.
pub fn nuvoton_voltage(raw: u8, factor: f32) -> f32 {
    0.008 * f32::from(raw) * factor
}

/// Напряжение eSIO (NCT668x): 12-битное значение, 1 мВ на единицу, плюс множитель входа.
pub fn esio_voltage(high: u8, low: u8, factor: f32) -> f32 {
    0.001 * (16.0 * f32::from(high) + f32::from(low >> 4)) * factor
}

/// Напряжение ITE: шаг АЦП зависит от чипа (`ite_adc_gain`).
pub fn ite_voltage(raw: u8, gain: f32, factor: f32) -> f32 {
    gain * f32::from(raw) * factor
}

/// Шаг АЦП ITE, В на единицу.
pub fn ite_adc_gain(chip: Chip) -> f32 {
    match chip {
        Chip::It8686E | Chip::It8688E | Chip::It8689E => 0.012,
        Chip::It8792E => 0.011,
        Chip::It8665E => 0.0109,
        _ => 0.016,
    }
}

/// Температура NCT679x: целая часть со знаком + полградуса из отдельного бита.
/// None вне диапазона −55…125 °C.
pub fn nuvoton_temp(integer: u8, half: bool) -> Option<f32> {
    let v = ((i32::from(integer as i8)) << 1) | i32::from(half);
    let t = 0.5 * v as f32;
    (-55.0..=125.0).contains(&t).then_some(t)
}

/// Температура eSIO: старший байт со знаком, бит 7 младшего — полградуса.
pub fn esio_temp(high: u8, low: u8) -> Option<f32> {
    let t = f32::from(high as i8) + 0.5 * f32::from(low >> 7);
    // 0 — типичное значение неподключённого входа.
    (t != 0.0 && (-55.0..=125.0).contains(&t)).then_some(t)
}

/// Однобайтовая температура (ITE TMPIN, «альтернативные» регистры Nuvoton 0x490..).
pub fn byte_temp(raw: u8) -> Option<f32> {
    let t = raw as i8;
    (t > 0 && t < 127).then_some(f32::from(t))
}

/// Часть id датчика из имени: "PECI 0" -> "peci_0", "PCH CPU max" -> "pch_cpu_max".
pub fn sensor_key(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect()
}

/// Скважность ШИМ 0–255 -> проценты.
pub fn pwm_percent(raw: u8) -> f32 {
    (f32::from(raw) / 2.55 * 10.0).round() / 10.0
}

// ---------- Nuvoton NCT6779D/679xD ----------

/// Регистры напряжений (банк 4: 0x480–0x48F).
pub const NCT_VOLTAGE_REGS: [u16; 16] =
    [0x480, 0x481, 0x482, 0x483, 0x484, 0x485, 0x486, 0x487, 0x488, 0x489, 0x48A, 0x48B, 0x48C, 0x48D, 0x48E, 0x48F];
/// VBAT (индекс 8) верен только при включённом мониторинге батареи (бит 0 регистра 0x5D).
pub const NCT_VBAT_INDEX: usize = 8;
pub const NCT_VBAT_CONTROL_REG: u16 = 0x005D;

/// Имя и множитель внутреннего делителя для входа напряжения NCT679x. Фиксированные выводы
/// (AVCC, 3VCC, 3VSB, VBAT) делятся пополам внутри чипа; остальное зависит от платы — "VinN" как есть.
pub fn nct_voltage_label(index: usize) -> (String, f32) {
    match index {
        0 => ("VCORE".into(), 1.0),
        2 => ("AVCC".into(), 2.0),
        3 => ("+3.3V".into(), 2.0),
        7 => ("3VSB".into(), 2.0),
        8 => ("VBAT".into(), 2.0),
        9 => ("VTT".into(), 1.0),
        i => (format!("Vin{i}"), 1.0),
    }
}

/// Регистры 13-битных счётчиков оборотов (SYSFANIN, CPUFANIN, AUXFANIN0..4).
pub const NCT_FAN_COUNT_REGS: [u16; 7] = [0x4B0, 0x4B2, 0x4B4, 0x4B6, 0x4B8, 0x4BA, 0x4CC];
pub const NCT_FAN_NAMES: [&str; 7] = ["SYSFAN", "CPUFAN", "AUXFAN0", "AUXFAN1", "AUXFAN2", "AUXFAN3", "AUXFAN4"];

pub fn nct_fan_count(chip: Chip) -> usize {
    match chip {
        Chip::Nct6779D => 5,
        Chip::Nct6796DR | Chip::Nct6797D | Chip::Nct6798D | Chip::Nct6799D => 7,
        _ => 6,
    }
}

/// Регистры текущей скважности ШИМ (только чтение).
pub fn nct_pwm_regs(chip: Chip) -> [u16; 7] {
    match chip {
        Chip::Nct6797D | Chip::Nct6798D | Chip::Nct6799D => [0x001, 0x003, 0x011, 0x013, 0x015, 0xA09, 0xB09],
        _ => [0x001, 0x003, 0x011, 0x013, 0x015, 0x017, 0x029],
    }
}

/// Регистры ID производителя (старший байт читается с битом HBACS в регистре банка).
pub const NCT_VENDOR_ID_HIGH: u16 = 0x804F;
pub const NCT_VENDOR_ID_LOW: u16 = 0x004F;
pub const NUVOTON_VENDOR_ID: u16 = 0x5CA3;

/// Слот температуры с выбором источника: регистр значения, полградуса (регистр, бит),
/// регистр источника (что именно сейчас измеряет этот слот).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TempSlot {
    pub reg: u16,
    pub half: Option<(u16, u8)>,
    pub source_reg: u16,
}

const fn slot(reg: u16, half_reg: u16, half_bit: u8, source_reg: u16) -> TempSlot {
    TempSlot { reg, half: Some((half_reg, half_bit)), source_reg }
}
const fn slot8(reg: u16, source_reg: u16) -> TempSlot {
    TempSlot { reg, half: None, source_reg }
}

/// Слоты температур NCT679xD (общая часть таблиц LHM для 6791…6799).
const NCT679X_SLOTS: [TempSlot; 15] = [
    slot(0x073, 0x074, 7, 0x100),
    slot(0x075, 0x076, 7, 0x200),
    slot(0x077, 0x078, 7, 0x300),
    slot(0x079, 0x07A, 7, 0x800),
    slot(0x07B, 0x07C, 7, 0x900),
    slot(0x07D, 0x07E, 7, 0xA00),
    slot(0x4A0, 0x49E, 6, 0xB00),
    slot8(0x027, 0x621),
    slot(0x150, 0x151, 7, 0x622),
    slot8(0x670, 0xC26),
    slot8(0x672, 0xC27),
    slot8(0x674, 0xC28),
    slot8(0x676, 0xC29),
    slot8(0x678, 0xC2A),
    slot8(0x67A, 0xC2B),
];
/// TSENSOR только у NCT6798D/NCT6799D.
const NCT6798_TSENSOR_SLOT: TempSlot = slot(0x4A2, 0x4A1, 7, 0xC00);
/// NCT6779D (таблица LHM «по умолчанию»).
const NCT6779_SLOTS: [TempSlot; 7] = [
    slot8(0x027, 0x621),
    slot(0x073, 0x074, 7, 0x100),
    slot(0x075, 0x076, 7, 0x200),
    slot(0x077, 0x078, 7, 0x300),
    slot(0x079, 0x07A, 7, 0x800),
    slot(0x07B, 0x07C, 7, 0x900),
    slot(0x150, 0x151, 7, 0x622),
];

pub fn nct_temp_slots(chip: Chip) -> Vec<TempSlot> {
    match chip {
        Chip::Nct6779D => NCT6779_SLOTS.to_vec(),
        Chip::Nct6798D | Chip::Nct6799D => {
            let mut v = NCT679X_SLOTS.to_vec();
            v.insert(7, NCT6798_TSENSOR_SLOT);
            v
        }
        _ => NCT679X_SLOTS.to_vec(),
    }
}

/// Источники температуры NCT67xx (значение регистра источника & 0x1F).
pub const SRC_TSENSOR: u8 = 10;

/// Имя источника температуры. None — источник, который не показываем (резерв, калибровка, виртуальный).
pub fn nct_temp_source_name(source: u8) -> Option<&'static str> {
    Some(match source {
        1 => "SYSTIN",
        2 => "CPUTIN",
        3 => "AUXTIN0",
        4 => "AUXTIN1",
        5 => "AUXTIN2",
        6 => "AUXTIN3",
        7 => "AUXTIN4",
        8 => "SMBUSMASTER0",
        9 => "SMBUSMASTER1",
        10 => "TSENSOR",
        16 => "PECI 0",
        17 => "PECI 1",
        18 => "PCH CPU max",
        19 => "PCH",
        20 => "PCH CPU",
        21 => "PCH MCH",
        22 => "DIMM 0-0",
        23 => "DIMM 0-1",
        24 => "DIMM 1-0",
        25 => "DIMM 1-1",
        _ => return None,
    })
}

/// «Альтернативные» однобайтовые регистры: читаются, если источник не попал ни в один слот.
pub fn nct_alt_temps(chip: Chip) -> Vec<(u8, u16)> {
    let mut v = vec![(1, 0x490), (2, 0x491), (3, 0x492), (4, 0x493), (5, 0x494), (6, 0x495)];
    if chip == Chip::Nct6779D {
        return v;
    }
    if matches!(chip, Chip::Nct6798D | Chip::Nct6799D) {
        v.push((SRC_TSENSOR, 0x496));
    }
    v.extend([(18, 0x400), (19, 0x401), (20, 0x402), (21, 0x404)]);
    v
}

// ---------- Nuvoton eSIO (NCT6683D/6686D/6687D) ----------

pub const ESIO_TEMP_REGS: [u16; 11] = [0x100, 0x102, 0x104, 0x106, 0x108, 0x10A, 0x10C, 0x10E, 0x110, 0x112, 0x114];
pub const ESIO_TEMP_NAMES: [&str; 7] = ["CPU", "System", "VRM MOS", "PCH", "CPU Socket", "PCIe x1", "M.2 #1"];

pub const ESIO_VOLTAGE_REGS: [u16; 14] =
    [0x120, 0x122, 0x124, 0x126, 0x128, 0x12A, 0x12C, 0x12E, 0x130, 0x13A, 0x13E, 0x136, 0x138, 0x13C];

/// Имя и множитель входа напряжения eSIO (множители — из прошивки чипа, не платы).
pub fn esio_voltage_label(index: usize) -> (String, f32) {
    match index {
        0 => ("+12V".into(), 12.0),
        1 => ("+5V".into(), 5.0),
        2 => ("VCORE".into(), 1.0),
        4 => ("DIMM".into(), 2.0),
        5 => ("CPU I/O".into(), 1.0),
        6 => ("CPU SA".into(), 1.0),
        8 => ("+3.3V".into(), 1.0),
        9 => ("VTT".into(), 1.0),
        10 => ("VREF".into(), 1.0),
        11 => ("VSB".into(), 1.0),
        12 => ("AVSB".into(), 1.0),
        13 => ("VBAT".into(), 1.0),
        i => (format!("Vin{i}"), 1.0),
    }
}

/// Регистры оборотов eSIO (16 бит, сразу RPM).
pub const ESIO_FAN_REGS: [u16; 16] =
    [0x140, 0x142, 0x144, 0x146, 0x148, 0x14A, 0x14C, 0x14E, 0x150, 0x152, 0x154, 0x156, 0x158, 0x15A, 0x15C, 0x15E];
/// Дополнительный вентилятор (SYS Fan 7 на некоторых MSI) — 13-битный счётчик.
pub const ESIO_FAN13_REG: u16 = 0x852;
/// Текущая скважность ШИМ первых 8 каналов.
pub const ESIO_PWM_REGS: [u16; 8] = [0x160, 0x161, 0x162, 0x163, 0x164, 0x165, 0x166, 0x167];
/// Страничный порт eSIO занят так долго, что захват можно считать брошенным.
pub fn esio_page_abandoned(busy_for: std::time::Duration, limit: std::time::Duration) -> bool {
    busy_for >= limit
}
/// Бит 7 = монитор запущен прошивкой (LHM сам его ставит; мы только читаем).
pub const ESIO_INIT_REG: u16 = 0x180;

// ---------- ITE ----------

pub const ITE_VENDOR_ID_REG: u8 = 0x58;
pub const ITE_VENDOR_IDS: [u8; 2] = [0x90, 0x7F];
pub const ITE_CONFIG_REG: u8 = 0x00;
pub const ITE_BANK_REG: u8 = 0x06;
/// Регистр выбора банка Nuvoton NCT677x/679x (в окне монитора).
pub const NUVOTON_BANK_SELECT_REG: u8 = 0x4E;

/// Можно ли писать в регистр `reg` окна монитора: только выбор банка (Nuvoton 0x4E, ITE 0x06).
pub fn is_bank_select_register(nuvoton_banked: bool, reg: u8) -> bool {
    if nuvoton_banked {
        reg == NUVOTON_BANK_SELECT_REG
    } else {
        reg == ITE_BANK_REG
    }
}
pub const ITE_FAN16_ENABLE_REG: u8 = 0x0C;
pub const ITE_FAN16_ENABLE_REG_ALT: u8 = 0x0B;
pub const ITE_TEMP_BASE_REG: u8 = 0x29;
pub const ITE_VOLTAGE_REGS: [u8; 13] = [0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2F, 0x2C, 0x2D, 0x2E];
pub const ITE_FAN_LOW: [u8; 6] = [0x0D, 0x0E, 0x0F, 0x80, 0x82, 0x4C];
pub const ITE_FAN_HIGH: [u8; 6] = [0x18, 0x19, 0x1A, 0x81, 0x83, 0x4D];
pub const ITE_FAN_LOW_ALT: [u8; 6] = [0x0D, 0x0E, 0x0F, 0x80, 0x82, 0x93];
pub const ITE_FAN_HIGH_ALT: [u8; 6] = [0x18, 0x19, 0x1A, 0x81, 0x83, 0x94];
/// Регистры текущей скважности ШИМ (8 бит).
pub const ITE_PWM_DUTY_REGS: [u8; 6] = [0x63, 0x6B, 0x73, 0x7B, 0xA3, 0xAB];

/// Состав входов чипа ITE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IteLayout {
    pub voltages: usize,
    pub temps: usize,
    pub fans: usize,
    pub pwms: usize,
    /// Шестой вентилятор в регистрах 0x93/0x94 (IT8665E).
    pub alt_6th_fan: bool,
    /// Нужно убедиться, что выбран банк 0 (IT8665E, иначе температуры и обороты врут).
    pub bank0_required: bool,
    /// Проверять, что чип принял индекс (у IT8688E обратное чтение индекса не работает).
    pub validate_index: bool,
    /// Девятый вход (регистр 0x2F) — внутренний AVCC3 с делителем на 2.
    pub avcc3: bool,
}

pub fn ite_layout(chip: Chip) -> IteLayout {
    let base = IteLayout {
        voltages: 9,
        temps: 3,
        fans: 3,
        pwms: 3,
        alt_6th_fan: false,
        bank0_required: false,
        validate_index: true,
        avcc3: false,
    };
    match chip {
        Chip::It8665E => IteLayout { voltages: 9, temps: 6, fans: 6, pwms: 6, alt_6th_fan: true, bank0_required: true, ..base },
        Chip::It8686E => IteLayout { voltages: 10, temps: 7, fans: 6, pwms: 5, avcc3: true, ..base },
        Chip::It8688E => IteLayout { voltages: 11, temps: 6, fans: 6, pwms: 5, avcc3: true, validate_index: false, ..base },
        Chip::It8689E => IteLayout { voltages: 10, temps: 6, fans: 6, pwms: 6, avcc3: true, ..base },
        _ => base,
    }
}

/// Имя и множитель входа напряжения ITE (3VSB и VBAT — внутренний делитель на 2).
pub fn ite_voltage_label(index: usize, layout: &IteLayout) -> (String, f32) {
    match index {
        7 => ("3VSB".into(), 2.0),
        8 => ("VBAT".into(), 2.0),
        9 if layout.avcc3 => ("AVCC3".into(), 2.0),
        i => (format!("Vin{i}"), 1.0),
    }
}

/// Какие вентиляторы ITE отключены (их 16-битный счётчик не включён прошивкой).
/// `modes` — регистр 0x0C, `alt_modes` — 0x0B (только для IT8665E).
pub fn ite_fans_disabled(layout: &IteLayout, modes: u8, alt_modes: Option<u8>) -> [bool; 6] {
    let mut d = [false; 6];
    if layout.fans >= 5 {
        d[3] = modes & (1 << 4) == 0;
        d[4] = modes & (1 << 5) == 0;
    }
    if layout.fans >= 6 {
        d[5] = if layout.alt_6th_fan {
            alt_modes.map(|m| m & (1 << 3) == 0).unwrap_or(false)
        } else {
            modes & (1 << 2) == 0
        };
    }
    d
}

/// Значение регистра банка ITE с выбранным банком 0 (биты 5–6 сброшены), если менять надо.
pub fn ite_bank0_value(current: u8) -> Option<u8> {
    (current & 0x60 != 0).then_some(current & 0x9F)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chip_table() {
        assert_eq!(nuvoton_chip(0xD4, 0x2B), Some(Chip::Nct6798D));
        assert_eq!(nuvoton_chip(0xD8, 0x02), Some(Chip::Nct6799D));
        assert_eq!(nuvoton_chip(0xD5, 0x92), Some(Chip::Nct6687D));
        assert_eq!(nuvoton_chip(0xD4, 0x41), Some(Chip::Nct6686D));
        assert_eq!(nuvoton_chip(0xC8, 0x03), Some(Chip::Nct6791D));
        assert_eq!(nuvoton_chip(0xC9, 0x13), Some(Chip::Nct6792DA));
        assert_eq!(nuvoton_chip(0xC5, 0x62), Some(Chip::Nct6779D));
        assert_eq!(nuvoton_chip(0xC5, 0x52), None);
        assert_eq!(nuvoton_chip(0xD4, 0x99), None);
        assert_eq!(nuvoton_chip(0xFF, 0xFF), None);
        assert_eq!(ite_chip(0x8686), Some(Chip::It8686E));
        assert_eq!(ite_chip(0x8733), Some(Chip::It8792E));
        assert_eq!(ite_chip(0xFFFF), None);
        assert_eq!(Chip::Nct6798D.name(), "Nuvoton NCT6798D");
        assert_eq!(Chip::Nct6687D.family(), Family::NuvotonEsio);
        assert_eq!(Chip::It8689E.family(), Family::Ite);
        assert_eq!(Chip::Nct6795D.family(), Family::NuvotonBanked);
        assert!(Chip::Nct6798D.has_io_space_lock());
        assert!(!Chip::Nct6779D.has_io_space_lock());
    }

    #[test]
    fn base_address() {
        assert!(valid_base(0x290));
        assert!(valid_base(0xA20));
        assert!(!valid_base(0x0000));
        assert!(!valid_base(0x00F8));
        assert!(!valid_base(0x0295));
        assert_eq!(normalize_base(0x295), 0x290);
        assert_eq!(normalize_base(0x207), 0x200);
    }

    #[test]
    fn fan_formulas() {
        // 13 бит: count = 0x0A<<5 | 0x09 = 329 -> 1.35e6/329 ≈ 4103 об/мин
        let rpm = nuvoton_fan13(0x0A, 0x09).unwrap();
        assert!((rpm - 4103.3).abs() < 0.5, "{rpm}");
        // максимум счётчика -> стоит
        assert_eq!(nuvoton_fan13(0xFF, 0x1F), Some(0.0));
        // слишком малый счётчик — мусор
        assert_eq!(nuvoton_fan13(0x00, 0x05), None);
        // ITE: 1.35e6 / (675*2) = 1000
        assert_eq!(ite_fan16(675), Some(1000.0));
        assert_eq!(ite_fan16(0xFFFF), Some(0.0));
        assert_eq!(ite_fan16(0x20), None);
        assert_eq!(esio_fan(0x04, 0xB0), Some(1200.0));
        assert_eq!(esio_fan(0xFF, 0xFF), None);
    }

    #[test]
    fn voltage_formulas() {
        // 0x96 = 150 * 8 мВ = 1.2 В
        assert!((nuvoton_voltage(150, 1.0) - 1.2).abs() < 1e-5);
        // 3VSB: 0xD0 = 208 * 8 мВ * 2 = 3.328 В
        assert!((nuvoton_voltage(208, 2.0) - 3.328).abs() < 1e-5);
        // eSIO: hi=0x3E lo=0x80 -> 16*62+8 = 1000 мВ, вход +12V (×12) -> 12 В
        assert!((esio_voltage(0x3E, 0x80, 12.0) - 12.0).abs() < 1e-4);
        // ITE IT8686E: 100 * 12 мВ = 1.2 В
        assert!((ite_voltage(100, ite_adc_gain(Chip::It8686E), 1.0) - 1.2).abs() < 1e-5);
        assert_eq!(nct_voltage_label(8), ("VBAT".to_string(), 2.0));
        assert_eq!(nct_voltage_label(5), ("Vin5".to_string(), 1.0));
        assert_eq!(esio_voltage_label(0), ("+12V".to_string(), 12.0));
        let l = ite_layout(Chip::It8686E);
        assert_eq!(ite_voltage_label(9, &l), ("AVCC3".to_string(), 2.0));
        let l2 = ite_layout(Chip::It8792E);
        assert_eq!(ite_voltage_label(7, &l2), ("3VSB".to_string(), 2.0));
    }

    #[test]
    fn temp_formulas() {
        assert_eq!(nuvoton_temp(45, true), Some(45.5));
        assert_eq!(nuvoton_temp(0xF6, false), Some(-10.0)); // -10 °C
        assert_eq!(nuvoton_temp(0x80, false), None); // -128: вне диапазона
        assert_eq!(esio_temp(40, 0x80), Some(40.5));
        assert_eq!(esio_temp(0, 0), None);
        assert_eq!(byte_temp(38), Some(38.0));
        assert_eq!(byte_temp(0x7F), None);
        assert_eq!(byte_temp(0), None);
        assert_eq!(nct_temp_source_name(2), Some("CPUTIN"));
        assert_eq!(nct_temp_source_name(31), None);
        assert_eq!(nct_temp_slots(Chip::Nct6798D).len(), 16);
        assert_eq!(nct_temp_slots(Chip::Nct6795D).len(), 15);
        assert!(nct_alt_temps(Chip::Nct6799D).contains(&(SRC_TSENSOR, 0x496)));
    }

    #[test]
    fn pwm_and_ite_bits() {
        assert_eq!(pwm_percent(255), 100.0);
        assert_eq!(pwm_percent(128), 50.2);
        assert_eq!(pwm_percent(0), 0.0);
        let l = ite_layout(Chip::It8686E);
        let d = ite_fans_disabled(&l, 0b0011_0100, None);
        assert_eq!(d, [false; 6]);
        let d = ite_fans_disabled(&l, 0, None);
        assert_eq!(d, [false, false, false, true, true, true]);
        let l = ite_layout(Chip::It8665E);
        let d = ite_fans_disabled(&l, 0b0011_0000, Some(0));
        assert_eq!(d, [false, false, false, false, false, true]);
        assert_eq!(ite_bank0_value(0x40), Some(0x00));
        assert_eq!(ite_bank0_value(0x9F), None);
        assert_eq!(ite_bank0_value(0xE1), Some(0x81));
    }

    #[test]
    fn only_bank_registers_writable() {
        assert!(is_bank_select_register(true, 0x4E));
        assert!(!is_bank_select_register(true, 0x06));
        assert!(is_bank_select_register(false, 0x06));
        assert!(!is_bank_select_register(false, 0x4E));
        // ни один регистр управления вентиляторами/ШИМ не проходит
        for r in [0x13u8, 0x15, 0x16, 0x17, 0x63, 0x6B, 0x01, 0x03, 0x09, 0x02] {
            assert!(!is_bank_select_register(true, r));
            assert!(!is_bank_select_register(false, r));
        }
    }

    #[test]
    fn sensor_keys() {
        assert_eq!(sensor_key("PECI 0"), "peci_0");
        assert_eq!(sensor_key("PCH CPU max"), "pch_cpu_max");
        assert_eq!(sensor_key("DIMM 0-1"), "dimm_0_1");
    }

    #[test]
    fn esio_abandon() {
        use std::time::Duration;
        let lim = Duration::from_secs(2);
        assert!(!esio_page_abandoned(Duration::from_millis(5), lim));
        assert!(esio_page_abandoned(Duration::from_secs(2), lim));
    }

    #[test]
    fn nct_layout() {
        assert_eq!(nct_fan_count(Chip::Nct6798D), 7);
        assert_eq!(nct_fan_count(Chip::Nct6793D), 6);
        assert_eq!(nct_pwm_regs(Chip::Nct6799D)[5], 0xA09);
        assert_eq!(nct_pwm_regs(Chip::Nct6795D)[5], 0x017);
    }
}
