# Changelog

## 0.9.1
- System processes show SYSTEM in the User column instead of the computer's name

## 0.9.0
- The btop view now looks like btop itself: frames with labels, a mirrored CPU graph, cores in their own box, memory, disks, network, GPU and processes. The colors are btop's too, and the menu can switch to SysMon theme colors
- Keyboard control as in btop: 1–5 boxes, arrows and Enter for a process, T close, K kill, F filter, E tree, H all keys
- Acer Predator and Nitro laptops: CPU temperature and fan speed from the firmware, no driver needed. Run as administrator
- New numbers: process threads, cached and free memory, disk busy time, real CPU frequency, temperature of each core (needs PawnIO)

## 0.8.0
- A new dense view replaced the first btop view and opened by default: no frames, dot graphs with one gradient, large numbers
- Every core has its own graph, hybrid processors show performance (P) and efficiency (E) cores separately
- Pause button or Space: the numbers freeze so you can read them, collection and notifications go on
- Processes: a Disk column, the heaviest process is highlighted, Details and End buttons for the selected one
- Point at a block to see the rest: clocks, fan, addresses, free space
- A new Dusk theme, on by default. A theme you chose yourself stays

## 0.7.2
- SysMon has its own icon on the shortcut, in Explorer, on the taskbar and in Alt+Tab

## 0.7.1
- Fixed: after turning the overlay off and on it did not return to its corner and moved closer to the center of the screen each time

## 0.7.0
- The first btop view: everything on one screen. Ctrl+B switches the view, blocks can be turned on and off
- The close button hides SysMon to the tray, the overlay and notifications keep working. Exit from the tray icon's menu
- A new settings window: sections on the left, switches instead of checkboxes, a note for every option
- The overlay window is split into blocks: overlay, profiles, appearance, metrics

## 0.6.0
- Start without a UAC prompt: SysMon creates a Task Scheduler task and updates the desktop shortcut. Windows asks for administrator rights once, during setup
- Autostart button with a choice of what to open at sign-in: the whole program or only the overlay
- `--overlay` command line option: start with the overlay only
- 27 color themes: Catppuccin, Tokyo Night, Dracula, Nord, One Dark, Rosé Pine, Kanagawa, Everforest, Gruvbox, Solarized, Monokai Pro, Ayu Mirage, GitHub, Synthwave '84 and others
- Each theme has its own colors for graphs and for normal, warning and critical states
- A theme gallery with live previews, your own accent color over any theme
- A soft background gradient, card shadows, buttons and menus in the accent color

## 0.5.1
- Wallpaper scaling: auto, fill, fit, stretch, original size. A vertical photo in a wide window is shown whole by default, with a blurred copy at the sides
- A preview in the wallpaper window: drag to move the picture, Ctrl+wheel to zoom. The position is remembered for each picture
- SysMon shows the photo's resolution and warns when it will look blurry
- Text stays readable on any photo: the shade adapts to its brightness
- The version is visible again in the properties of sysmon.exe (MSVC build)

## 0.5.0
- Your own photo as a theme: choose a picture or drop it into the window
- Colors are picked from the photo, the light or dark base depends on its brightness
- Card glass: liquid, frosted or none
- A wallpaper gallery, pictures from the `wallpapers` folder next to `sysmon.exe` appear in it by themselves
- Buttons in each card take their color from the part of the photo near them
- Settings for photo brightness, card density and picture position

## 0.4.2
- The program's name is written SysMon everywhere: window title, tray, notifications and overlay

## 0.4.1
- Fixed the thread count (it was 0), added the handle count
- Sensors: a card for each device, even columns, minimum and maximum since start
- Battery and System match the other sections, battery health
- A "no administrator rights" badge tells what is hidden and restarts the program with rights
- Process and app history tables use the full width, unavailable processes show a dash instead of 0 B
- Columns in Startup and other tables no longer overlap
- Settings windows no longer open collapsed, metrics without data have clear names

## 0.4
- Motherboard fans, voltages and temperatures directly over Super I/O (Nuvoton, ITE) with PawnIO, without LibreHardwareMonitor
- AMD (ADLX) and Intel (IGCL) GPUs: temperature, power, clocks, fan
- Notifications: rules for any metric, shown in the program and in Windows
- Overview layout: drag, add and remove cards, choose the number of columns
- Overlay profiles: ready-made ones and your own

## 0.3
- Connections section (TCP and UDP, IPv4 and IPv6): filters, grouping by process, the most active processes
- Network and Connections columns in the process table
- A new interface in the Windows 11 style
- CPU temperature and power with the PawnIO driver (Intel and AMD, administrator only)

## 0.2
- Services, Startup, Users and App history tabs
- A process details window
- Hotkeys (Ctrl+Shift+O overlay, L click-through, K corner, M show the window) and a tray icon
- GPU temperature of any vendor with D3DKMT, disk SMART (NVMe and SATA)
- Themes, CSV export and continuous recording
- Fixed endless redrawing with the overlay on
