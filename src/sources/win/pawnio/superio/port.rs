//! Доступ к Super I/O через модуль PawnIO LpcIO — только то, что нужно для чтения.
//!
//! Что модуль разрешает (LpcIO.p): после `ioctl_select_slot` — порты конфигурации выбранного слота
//! (0x2E/0x2F или 0x4E/0x4F); после `ioctl_find_bars` (в режиме конфигурации) — 8-портовые окна
//! найденных базовых адресов логических устройств. Каждое обращение — под мьютексом
//! `Global\Access_ISABUS.HTP.Method` (этого требует документация модуля); держит его вызывающий.
//!
//! Что пишем мы (и только это):
//! * в индексный порт конфигурации — стандартные последовательности входа/выхода из режима
//!   конфигурации и номер регистра для чтения (`ioctl_superio_inb/inw` делают это сами);
//! * регистр 0x07 (выбор логического устройства) — чтобы прочитать базовый адрес монитора
//!   (`ioctl_find_bars` внутри модуля так же перебирает 0x07 по всем LDN и читает 0x60–0x63);
//! * в окне монитора: индексный порт (base+5), регистр банка (Nuvoton: индекс 0x4E через base+6,
//!   eSIO: страничный порт base+4 — номер страницы и 0xFF «свободно», ITE: биты банка регистра
//!   0x06 — только сброс в банк 0). Порт данных (base+6) пишется только из `write_bank_register`,
//!   который пропускает лишь регистры банка (`calc::is_bank_select_register`).
//!
//! Регистры управления вентиляторами, ШИМ, режимов и любые регистры значений не пишутся никогда:
//! для этого здесь просто нет функций.
//!
//! Portions derived from LibreHardwareMonitor (MPL-2.0), files
//! LibreHardwareMonitorLib/KernelDriver/PawnIo/LpcPort.cs and
//! LibreHardwareMonitorLib/KernelDriver/RawSuperIoRegister.cs (config-mode sequences, banked/paged
//! register read protocol). This file is subject to the terms of the Mozilla Public License, v. 2.0.
//! If a copy of the MPL was not distributed with this file, You can obtain one at
//! http://mozilla.org/MPL/2.0/.

use std::cell::Cell;
use std::time::{Duration, Instant};

use super::super::driver::Module;
use super::calc;

const DEVICE_SELECT_REGISTER: u8 = 0x07;

/// Порт конфигурации Super I/O (один слот, свой экземпляр модуля LpcIO).
pub struct LpcPort {
    m: Module,
    /// 0x2E или 0x4E.
    pub index_port: u16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConfigMode {
    /// Winbond/Nuvoton/Fintek: 0x87, 0x87; выход 0xAA.
    Nuvoton,
    /// ITE: 0x87, 0x01, 0x55, 0x55 (0xAA для 0x4E); выход — 0x02 в регистр 0x02.
    Ite,
}

impl LpcPort {
    /// `slot` 0 — 0x2E/0x2F, 1 — 0x4E/0x4F.
    pub fn new(m: Module, slot: u8) -> Result<LpcPort, String> {
        let mut out = [0u64; 0];
        m.execute("ioctl_select_slot", &[u64::from(slot)], &mut out)
            .map_err(|hr| format!("LpcIO: ioctl_select_slot: 0x{hr:08X}"))?;
        Ok(LpcPort { m, index_port: if slot == 0 { 0x2E } else { 0x4E } })
    }

    pub fn into_module(self) -> Module {
        self.m
    }

    fn outb(&self, port: u16, value: u8) -> bool {
        let mut out = [0u64; 0];
        self.m.execute("ioctl_pio_outb", &[u64::from(port), u64::from(value)], &mut out).is_ok()
    }

    /// Вход в режим конфигурации.
    pub fn enter(&self, mode: ConfigMode) {
        let p = self.index_port;
        match mode {
            ConfigMode::Nuvoton => {
                self.outb(p, 0x87);
                self.outb(p, 0x87);
            }
            ConfigMode::Ite => {
                self.outb(p, 0x87);
                self.outb(p, 0x01);
                self.outb(p, 0x55);
                self.outb(p, if p == 0x4E { 0xAA } else { 0x55 });
            }
        }
    }

    /// Выход из режима конфигурации.
    pub fn exit(&self, mode: ConfigMode) {
        let p = self.index_port;
        match mode {
            ConfigMode::Nuvoton => {
                self.outb(p, 0xAA);
            }
            ConfigMode::Ite => {
                // Второй чип ITE на 0x4E (IT879x) из режима не выводим — как LHM: иначе он
                // может «залипнуть» и при следующем входе отдавать неверный ID.
                if p != 0x4E {
                    self.outb(p, 0x02);
                    self.outb(p + 1, 0x02);
                }
            }
        }
    }

    /// Чтение регистра конфигурации (модуль сам пишет индекс и читает данные).
    pub fn read_byte(&self, reg: u8) -> Option<u8> {
        self.m.call1("ioctl_superio_inb", u64::from(reg)).map(|v| v as u8)
    }

    /// Слово из двух регистров конфигурации (старший байт в `reg`).
    pub fn read_word(&self, reg: u8) -> Option<u16> {
        self.m.call1("ioctl_superio_inw", u64::from(reg)).map(|v| v as u16)
    }

    /// Выбор логического устройства (регистр 0x07) — только чтобы прочитать его базовый адрес.
    pub fn select_ldn(&self, ldn: u8) -> bool {
        let mut out = [0u64; 0];
        self.m
            .execute("ioctl_superio_outb", &[u64::from(DEVICE_SELECT_REGISTER), u64::from(ldn)], &mut out)
            .is_ok()
    }

    /// Найти базовые адреса логических устройств: после этого модуль разрешит обращения к ним.
    pub fn find_bars(&self) -> bool {
        let mut out = [0u64; 0];
        self.m.execute("ioctl_find_bars", &[], &mut out).is_ok()
    }
}

/// Протокол чтения регистров монитора.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Nuvoton NCT677x/679x: банк в регистр 0x4E, затем индекс и чтение данных.
    NuvotonBanked,
    /// Nuvoton eSIO (NCT668x): страница в base+4 (0xFF — свободно), индекс base+5, данные base+6.
    NuvotonEsio,
    /// ITE: индекс base+5, данные base+6; `validate` — проверить, что чип принял индекс.
    Ite { validate: bool },
}

const INDEX_OFFSET: u16 = 0x05;
const DATA_OFFSET: u16 = 0x06;
const ESIO_PAGE_OFFSET: u16 = 0x04;
const NUVOTON_BANK_SELECT: u8 = calc::NUVOTON_BANK_SELECT_REG;
const ESIO_PAGE_RELEASED: u8 = 0xFF;
/// Сколько ждать в тике, пока другая программа освободит страничный порт eSIO.
const ESIO_WAIT: Duration = Duration::from_millis(5);
/// Сколько порт должен быть занят подряд, чтобы считать захват брошенным.
const ESIO_ABANDONED: Duration = Duration::from_secs(2);

/// Окно аппаратного монитора: модуль (с найденными BAR), базовый адрес и протокол.
pub struct Hwm {
    m: Module,
    pub base: u16,
    pub access: Access,
    /// eSIO: с какого момента страничный порт непрерывно занят.
    esio_busy_since: Cell<Option<Instant>>,
}

impl Hwm {
    pub fn new(port: LpcPort, base: u16, access: Access) -> Hwm {
        Hwm { m: port.into_module(), base, access, esio_busy_since: Cell::new(None) }
    }

    fn inb(&self, port: u16) -> Option<u8> {
        self.m.call1("ioctl_pio_inb", u64::from(port)).map(|v| v as u8)
    }

    /// Единственная запись в окно монитора. Вызывается только для индексного порта, регистра
    /// банка Nuvoton и страничного порта eSIO (см. функции ниже).
    fn outb(&self, port: u16, value: u8) -> Option<()> {
        debug_assert!(port >= self.base + ESIO_PAGE_OFFSET && port <= self.base + DATA_OFFSET);
        let mut out = [0u64; 0];
        self.m.execute("ioctl_pio_outb", &[u64::from(port), u64::from(value)], &mut out).ok().map(|_| ())
    }

    fn set_index(&self, reg: u8) -> Option<()> {
        self.outb(self.base + INDEX_OFFSET, reg)
    }

    /// Единственная запись в порт данных окна монитора: значение регистра выбора банка.
    /// Разрешены только Nuvoton 0x4E (банк) и ITE 0x06 (биты 5–6 — банк); всё прочее отвергается.
    fn write_bank_register(&self, reg: u8, value: u8) -> Option<()> {
        // eSIO банк выбирается страничным портом, в порт данных при этом не пишем ничего.
        if self.access == Access::NuvotonEsio || !calc::is_bank_select_register(self.access == Access::NuvotonBanked, reg) {
            return None;
        }
        self.set_index(reg)?;
        self.outb(self.base + DATA_OFFSET, value)
    }

    fn read_indexed(&self, reg: u8) -> Option<u8> {
        self.set_index(reg)?;
        self.inb(self.base + DATA_OFFSET)
    }

    /// Чтение регистра монитора по 16-битному адресу (старший байт — банк/страница).
    pub fn read(&self, addr: u16) -> Option<u8> {
        let bank = (addr >> 8) as u8;
        let reg = (addr & 0xFF) as u8;
        match self.access {
            Access::NuvotonBanked => {
                // Выбор банка: индекс 0x4E, затем номер банка в порт данных — это регистр банка.
                self.write_bank_register(NUVOTON_BANK_SELECT, bank)?;
                self.read_indexed(reg)
            }
            Access::NuvotonEsio => self.read_esio(bank, reg),
            Access::Ite { validate } => {
                let v = self.read_indexed(reg)?;
                if validate && self.inb(self.base + INDEX_OFFSET)? != reg {
                    return None;
                }
                Some(v)
            }
        }
    }

    /// eSIO: свободен ли страничный порт (0xFF). Вызывается раз в тик перед чтением.
    ///
    /// Чужая транзакция длится микросекунды, поэтому ждём недолго; если порт занят дольше
    /// `ESIO_ABANDONED` подряд (между тиками), захват брошен (программа упала посреди обращения) —
    /// освобождаем его записью 0xFF, как LHM. Раньше этого срока страницу не трогаем: иначе чужая
    /// запись могла бы уйти не в ту страницу.
    pub fn esio_ready(&self) -> bool {
        let page_port = self.base + ESIO_PAGE_OFFSET;
        let start = Instant::now();
        loop {
            let Some(a) = self.inb(page_port) else { return false };
            if a == ESIO_PAGE_RELEASED {
                self.esio_busy_since.set(None);
                return true;
            }
            if start.elapsed() >= ESIO_WAIT {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let since = self.esio_busy_since.get().unwrap_or(start);
        self.esio_busy_since.set(Some(since));
        if calc::esio_page_abandoned(since.elapsed(), ESIO_ABANDONED) {
            self.esio_busy_since.set(None);
            return self.outb(page_port, ESIO_PAGE_RELEASED).is_some();
        }
        false
    }

    fn read_esio(&self, page: u8, index: u8) -> Option<u8> {
        let page_port = self.base + ESIO_PAGE_OFFSET;
        // Страницу занял кто-то другой — не вмешиваемся, пропускаем регистр.
        if self.inb(page_port)? != ESIO_PAGE_RELEASED {
            return None;
        }
        self.outb(page_port, page)?;
        let v = self.outb(self.base + INDEX_OFFSET, index).and_then(|_| self.inb(self.base + DATA_OFFSET));
        // Освободить страницу в любом случае.
        let _ = self.outb(page_port, ESIO_PAGE_RELEASED);
        v
    }

    /// Пара регистров (старший, младший) по адресам `addr` и `addr + 1`.
    pub fn read_pair(&self, addr: u16) -> Option<(u8, u8)> {
        Some((self.read(addr)?, self.read(addr + 1)?))
    }

    /// ITE: выбрать банк 0 (биты 5–6 регистра 0x06), если выбран другой. Запись — только биты
    /// банка, остальные биты регистра сохраняются. Нужна IT8665E (иначе значения из чужого банка).
    pub fn ite_select_bank0(&self) -> Option<()> {
        if !matches!(self.access, Access::Ite { .. }) {
            return None;
        }
        let cur = self.read(u16::from(calc::ITE_BANK_REG))?;
        if let Some(v) = calc::ite_bank0_value(cur) {
            self.write_bank_register(calc::ITE_BANK_REG, v)?;
        }
        Some(())
    }
}
