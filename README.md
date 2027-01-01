# SysMon

A system monitor for Windows, written in Rust with egui. It has a view that looks and works like btop, a classic
view with sections, every sensor it can reach, and an overlay for games.

![The btop view with sample data](docs/btop.png)

The program's interface is in Russian. The btop view uses the same English labels as btop itself.

This is an early version. If something crashes or shows a wrong number, please open an
[issue](https://github.com/SlaRk152/SysMon/issues) and say which Windows, CPU and GPU you have and what happened.

## Try it
1. Download `sysmon.exe` from the latest [release](https://github.com/SlaRk152/SysMon/releases). It is a single file, nothing to install.
2. Windows may show a SmartScreen warning because the program is not signed. Choose "More info", then "Run anyway".
3. Run it as administrator. Without that it still works, but some sensors and the network traffic of each process are missing.
4. On Acer Predator and Nitro laptops the CPU temperature and fans need no driver. On other computers, and for the
   temperature of each core, install the free [PawnIO](https://pawnio.eu) driver, which LibreHardwareMonitor and FanControl also use.
   SysMon can also read the sensors of a running LibreHardwareMonitor or HWiNFO (with shared memory turned on).

CSV exports and recordings are saved to `Documents\SysMon`.

## Keys in the btop view

| Key | Action |
| --- | --- |
| `1` `2` `3` `4` `5` | show or hide cpu, mem, net, proc, gpu |
| `P` | next layout: full, stat, proc |
| `Esc` or `M` | menu |
| `+` `-` | update less or more often |
| `Space` | pause |
| `↑` `↓` `Enter` | choose a process, show its details |
| `T` `K` | ask the program to close, kill it |
| `F` `Delete` | filter, clear the filter |
| `←` `→` `R` `E` `C` | sort column, reverse, tree, percent of one core |
| `D` `I` `S` `G` | disks, disk graphs, swap as a disk, memory graphs |
| `B` `N` `A` `Y` `Z` | previous or next network adapter, auto scale, shared scale, reset the counter |
| `H` | all keys |
| `Ctrl+B` | switch between the btop view and the classic view |

## What differs from btop
- Windows has no load average, so that number is an estimate based on the processor queue.
- There is no interrupt signal. `T` asks the program's windows to close, `K` ends the process at once.
- CPU power and the temperature of each core need the PawnIO driver.

## Build
    cargo build --release                                  # on Windows, MSVC or GNU
    cargo build --release --target x86_64-pc-windows-gnu   # from Linux, needs mingw-w64

## Where the numbers come from
- sysinfo: CPU, memory, disks, network, processes, GPUs of any vendor, ACPI temperatures
- NVML: NVIDIA temperature, power, clocks, fan, encoder and decoder
- ADLX and IGCL: AMD and Intel GPUs
- PawnIO: CPU temperature and power, motherboard fans and voltages
- Acer Predator and Nitro firmware over WMI (`AcerGamingFunction`, read only): CPU temperature and fans
- Windows performance counters: real CPU frequency, disk busy time
- LibreHardwareMonitor or OpenHardwareMonitor over WMI, HWiNFO shared memory
- Battery: GetSystemPowerStatus and IOCTL
- Network of each process: GetExtendedTcpTable and GetExtendedUdpTable for connections, ETW Microsoft-Windows-Kernel-Network for traffic (administrator only)

## Code
- `src/model.rs`: one snapshot of the system and the list of metrics
- `src/collector.rs`: background collection, history, commands
- `src/sources/`: the sources, each one implements the `Source` trait
- `src/ui/`: the window, `btop.rs` is the btop view, `term.rs` draws its frames and dot graphs

What changed in each version: [CHANGELOG.md](CHANGELOG.md).

## License
GPL-3.0-or-later, see [LICENSE](LICENSE).

The JetBrains Mono font is built in under OFL 1.1, see `res/fonts/OFL.txt`. The PawnIO modules in `res/pawnio` are
LGPL-2.1-or-later. The Super I/O code comes from LibreHardwareMonitor under MPL-2.0. Details are in `res/pawnio/NOTICE.txt`.
