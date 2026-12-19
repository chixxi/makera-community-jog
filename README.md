# Makera Community Jog

**A wireless jog dial and live dashboard for Makera CNC machines, running on an
inexpensive round-screen rotary knob.**

Turn it to jog. Glance at it to see how far the job is. Get a buzz on your desk when the
machine wants the next tool. It talks to the machine over Wi-Fi, has smooth animations
and a liquid-light look, and runs at about 60 fps on a small ESP32-S3.

<p align="center">
  <img src="docs/images/hero.png" alt="Eight screens of the knob: job status, job controls, jog, tools, probing, actions, feed and spindle override, tool change" width="100%">
</p>

> [!WARNING]
> **Please read before you use it.**
>
> - **100 % AI-coded.** Every line of this project was written by an AI (Claude), steered
>   and tested by a human. It has not been reviewed line by line by an experienced
>   embedded developer.
> - **Use entirely at your own risk.** This software moves a real CNC machine. A bug can
>   crash the spindle into your work, your fixture or the machine itself. Nobody gives any
>   warranty, and nobody is liable for damage to machines, tools, parts or people.
> - **Barely tested.** So far it has only been used on **one Makera Z1 Pro** running the
>   **Community firmware 2.3.0-RC3**. Other machines and firmware versions may behave
>   differently or not work at all.
> - **This is not an emergency stop.** Always keep the machine's own E-stop within reach.
>
> This project is not affiliated with or endorsed by Makera Inc. or the Carvera Community.

---

## Contents

- [What works](#what-works)
- [Hardware to buy](#hardware-to-buy)
- [Features](#features)
- [Screens](#screens)
- [Getting started](#getting-started)
- [Installing a pre-built release](#installing-a-pre-built-release)
- [Building and flashing](#building-and-flashing)
- [Safety behaviour](#safety-behaviour)
- [How it talks to the machine](#how-it-talks-to-the-machine)
- [Project layout](#project-layout)
- [License](#license)

---

## What works

| Machine / firmware | Status |
|---|---|
| **Makera Z1 Pro**, Community firmware 2.3.0-RC3 | ✅ Used and tested (the only tested setup) |
| Makera Z1 / Z1 Pro, other Community firmware versions | 🟡 Should work, untested |
| Makera Z1 / Z1 Pro, Makera's own firmware | 🟡 Supported in the code, untested. No probing cycles (they are Community-only), and the jog speed is read differently |
| Makera Carvera (original) | 🟡 Untested. The code knows about its second anchor (*Go to → Anchor 2*) |
| Makera Carvera Air | ❓ Unknown |

| Knob hardware | Status |
|---|---|
| JC3636K518 without battery (USB powered) | ✅ Tested |
| JC3636K518 with battery | 🟡 Battery percentage implemented but not tested on a real battery unit |

| Feature | Status |
|---|---|
| Status, job progress, tool list, notifications | ✅ Used daily |
| Jogging | ✅ Tested |
| Scaling (feed/spindle override), fans | ✅ Tested |
| Vacuum &amp; light | 🟡 New, not yet tested on a machine |
| Z height probing (3D and wired probe) | 🟡 New, not yet tested on a machine |
| Display off | ✅ Tested in the simulator and tests |
| Pause / resume / stop | ✅ Tested |
| Home, tool change, calibrate | ✅ Tested |
| Go to (clearance, work origin, anchors) | 🟡 Implemented, lightly tested |
| 3D probing cycles | 🟡 Implemented to match the Community Controller's commands, lightly tested |
| Camera | ✅ Tested |

If you try it on another machine or firmware, please open an issue and say how it went.

---

## Hardware to buy

You need exactly one thing: the **JC3636K518 ESP32-S3 rotary knob display**
(by Guition, sold on AliExpress and similar shops). Search for **"JC3636K518"** or
"ESP32-S3 1.8 inch knob display 360×360". It comes **with or without a built-in
battery**; both work.

| Part | What's in it |
|---|---|
| Processor | ESP32-S3R8 (dual core, 240 MHz, 8 MB PSRAM), 16 MB flash |
| Display | 1.8″ round IPS, 360 × 360, ST77916 over QSPI |
| Touch | CST816 capacitive touch |
| Input | Rotary knob (encoder) around the screen |
| Haptics | DRV2605 vibration motor driver |
| Connectivity | 2.4 GHz Wi-Fi, USB-C |

Make sure it says **JC3636K518**: similar-looking knobs with other chips or displays
will not run this firmware.

You also need:

- A **USB-C cable** (data, not charge-only) to flash it, and a USB power supply to run it.
- A **Makera machine** on the same Wi-Fi network as the knob.
- A computer (macOS or Linux) to build and flash the firmware once.

Nothing has to be soldered or opened.

---

## Features

**Status at a glance**
- Large clock while idle, machine state, current tool, Wi-Fi and machine connection.
- During a job: overall progress and progress until the next tool change, side by side,
  with two progress rings, elapsed time and time left.
- Optional battery percentage (battery version of the knob).

**Jogging**
- Pick an axis (X, Y, Z, A), pick a step (0.01 / 0.1 / 1 / 10 mm), turn.
- Work or machine coordinates (tap the number).
- Invert the knob per axis. Locked whenever the machine isn't idle.

**Job control**
- Pause (tap) and resume (hold), feed hold and release, stop (long hold).
- Tool list of the running job, read from the G-code file: every tool change, which tools
  are done, what's next.

**Notifications that take over the screen and buzz**
- Tool change (with the tool's name and diameter), *Hold to continue*.
- Pause, alarms with the reason, *Unlock & Stay* / *Unlock & Move*.
- Job finished, job stopped, connection lost during a job.

**Machine actions**
- Home, change tool (wheel of all tools, including the 3D probe), calibrate tool length.
- Go to clearance, work origin, the job's path origin, anchor 1 and anchor 2.

**Probing** (Community firmware)
- **Z height** first: sets Z zero on the top of the part, right where the probe is or at
  the work origin. Works with the **3D probe and with the wired probe**, using the
  firmware's own Z probe (`M495`).
- With the 3D probe: outside corners, inside corners, single axis, bore/pocket,
  boss/block, angle, probe tip, calibration, 4th axis and probe length.
- Each type has an animated picture of what will be probed, and every direction and
  value is explained on screen.
- Sends exactly the commands the Community Controller would (`M460`…`M469`, `M491`).
  Values are remembered.
- Offers to put the 3D probe in if no probe is in, and is locked while a job runs.

**Overrides, vacuum, light and fans**
- Feed and spindle override, 10–200 % with a stop at 100 %, plus real feed and speed.
- External vacuum: off, automatic (on with the spindle) or a power set by hand, always
  showing the power it really runs at. Machine light on and off.
- Spindle and power-unit fan speed and temperature.

**Camera**
- The machine's camera live on the round screen, zoom with the knob, drag to look around.

**Settings** (hold the screen for 5 seconds)
- Wi-Fi with an on-screen keyboard, automatic machine discovery or manual IP, and a
  machine name that follows the machine when its address or name changes.
- Time zone and 24-hour clock, brightness, colour, display rotation.
- Dim after a while, and turn the display off completely after a longer while
  (default 30 minutes). The touch or turn that wakes it does nothing else.
- Show, hide and reorder screens.
- Jog speeds, knob direction, per-axis invert, haptics, battery indicator.
- Everything is saved and survives a power cut.

---

## Screens

Swipe left and right to move between screens. Every screen can be hidden or moved in
the settings, except Status (always first) and Camera (always last).

<table>
<tr>
<td align="center" width="25%"><img src="docs/images/status.png" width="200"><br><b>Status</b><br><sub>Idle: clock, machine, tool</sub></td>
<td align="center" width="25%"><img src="docs/images/status-job.png" width="200"><br><b>Status during a job</b><br><sub>Whole job and until the next tool</sub></td>
<td align="center" width="25%"><img src="docs/images/job.png" width="200"><br><b>Job</b><br><sub>Pause, feed hold, stop</sub></td>
<td align="center" width="25%"><img src="docs/images/jog.png" width="200"><br><b>Jog</b><br><sub>Axis, step, turn</sub></td>
</tr>
<tr>
<td align="center" width="25%"><img src="docs/images/tools.png" width="200"><br><b>Tools</b><br><sub>Every tool change of the job</sub></td>
<td align="center" width="25%"><img src="docs/images/scaling.png" width="200"><br><b>Scaling</b><br><sub>Feed and spindle override</sub></td>
<td align="center" width="25%"><img src="docs/images/vacuum.png" width="200"><br><b>Vacuum &amp; light</b><br><sub>Off, auto or power; light on/off</sub></td>
<td align="center" width="25%"><img src="docs/images/fans.png" width="200"><br><b>Fans</b><br><sub>Temperatures and fan speed</sub></td>
</tr>
<tr>
<td align="center" width="25%"><img src="docs/images/actions.png" width="200"><br><b>Actions</b><br><sub>Home, change, calibrate, go to</sub></td>
<td align="center" width="25%"><img src="docs/images/goto.png" width="200"><br><b>Go to</b><br><sub>Clearance, origins, anchors</sub></td>
<td align="center" width="25%"><img src="docs/images/probing.png" width="200"><br><b>Probing</b><br><sub>Z height first, then 3D cycles</sub></td>
<td align="center" width="25%"><img src="docs/images/probing-z.png" width="200"><br><b>Probing: Z height</b><br><sub>3D or wired probe</sub></td>
</tr>
<tr>
<td align="center" width="25%"><img src="docs/images/probing-direction.png" width="200"><br><b>Probing: direction</b><br><sub>Which corner, side or axis</sub></td>
<td align="center" width="25%"><img src="docs/images/probing-values.png" width="200"><br><b>Probing: values</b><br><sub>Set, then hold to probe</sub></td>
<td align="center" width="25%"><img src="docs/images/camera.png" width="200"><br><b>Camera</b><br><sub>Live, zoom with the knob</sub></td>
<td align="center" width="25%"><img src="docs/images/tool-change.png" width="200"><br><b>Tool change</b><br><sub>Takes over the screen and buzzes</sub></td>
</tr>
<tr>
<td align="center" width="25%"><img src="docs/images/alarm.png" width="200"><br><b>Alarm</b><br><sub>Reason, unlock options</sub></td>
<td align="center" width="25%"><img src="docs/images/done.png" width="200"><br><b>Job complete</b><br><sub>With the total time</sub></td>
<td align="center" width="25%"><img src="docs/images/settings.png" width="200"><br><b>Settings</b><br><sub>Hold any screen 5 s</sub></td>
<td align="center" width="25%"><img src="docs/images/screens.png" width="200"><br><b>Screens</b><br><sub>Show, hide, reorder</sub></td>
</tr>
<tr>
<td align="center" width="25%"><img src="docs/images/keyboard.png" width="200"><br><b>Keyboard</b><br><sub>For Wi-Fi passwords</sub></td>
<td align="center" width="25%"><img src="docs/images/battery.png" width="200"><br><b>Battery</b><br><sub>On the battery version</sub></td>
</tr>
</table>

<sub>Pictures are rendered by the desktop simulator in this repository, from the same code
that runs on the knob.</sub>

### Using each screen

| | |
|---|---|
| **Everywhere** | Swipe left / right to change screens. Hold 5 s for settings. In settings: turn to scroll, tap to select, swipe right to go back. |
| **Boot** | Shows *A Jog for Makera by chixxi* and the installed version. |
| **Status** | While a job runs, the outer ring and left number are the whole job; the amber ring and right number are this tool's share, until the next tool change. |
| **Job** | Tap the big button to pause (`suspend`), hold it to resume. *Feed hold* (`!`) is a tap, releasing it (`~`) a hold. *Stop* (`abort`) needs a 1.5 s hold. Without a job it says so. |
| **Jog** | Tap an axis, tap a step, turn. Tap the number to switch between work and machine coordinates. Tap the axis again to release it. |
| **Tools** | Turn to look through the job's tool changes, tap the middle to follow the machine again. |
| **Scaling** | Tap a side, turn to set. A stop at 100 % (pause, then keep turning). On the right-hand side, here and on Fans, turning left is more: the arc runs that way. |
| **Vacuum & light** | Tap the vacuum, then turn: all the way down is *Off*, one click up is *Auto* (on with the spindle, at the machine's vacuum power), further up sets the power by hand. The arc and number always show what the vacuum really does, in *Auto* too. Tap the light to switch it. |
| **Fans** | Tap a side, turn to set. The machine also regulates its fans by temperature and may overrule you; the knob then shows *automatic*. |
| **Actions** | Hold *Home* or *Calibrate*. Tap *Change*, turn to the tool, hold. Tap *Go to*, turn to the place, hold. Anything that moves the machine needs a hold, never just a tap. |
| **Probing** | *Z height* (first) needs no values: pick *Here* or *Work origin* and hold; it works with the 3D probe or the wired probe. For the rest: turn to choose what to probe, tap. Turn to choose the direction, tap. Tap a value to edit it, turn, tap again. Values marked *Set* are required; optional ones can be turned down to *auto*. Hold to probe. |
| **Camera** | Turn to zoom, drag to look around, tap to reset. |

---

## Getting started

1. [Install a pre-built release](#installing-a-pre-built-release), or
   [build and flash](#building-and-flashing) it yourself.
2. On the knob, hold the screen for 5 seconds to open **Settings**.
3. **Wi-Fi**: pick your network and type the password with the knob and the keyboard.
4. **Machine**: the knob looks for Makera machines on the network. Pick yours, or enter
   its IP address. It takes the name the machine announces; change it under **Name**.
5. **Time → Time zone**.
6. Swipe right to go back. The status screen should show your machine's name with a green
   dot.

Worth knowing in the settings:

- **Jog → Invert X / Y / Z / A** turns a single axis around. *Reverse knob* turns the
  knob around everywhere.
- **Display → Turn off after** (default 30 minutes) switches the screen off completely
  after *Dim after* has dimmed it. Any touch or turn wakes it, and does nothing else;
  no jog axis is still chosen. *Never* keeps it dimmed only.
- **Display → Rotation** turns the picture in quarter turns, for when the cable has to
  come out another side.
- **Display → Battery**: *Auto* (default) shows the battery once the knob has run on
  it; *Always shown*; *Hidden*.
- **Screens**: the switch shows or hides a screen. Tap a name to pick it up, turn to
  move it, tap to drop it.

---

## Installing a pre-built release

No Rust or toolchain needed, only Python's `esptool`. Works on macOS, Linux and Windows.

> [!IMPORTANT]
> Releases are **alpha**: expect bugs. Read the [warning](#makera-community-jog) at the
> top first.

1. Download the latest files from the
   [Releases page](https://github.com/chixxi/makera-community-jog/releases):
   `a-jog-…-full.bin` for a first install, `a-jog-…-update.bin` to update.
2. Install esptool:

   ```bash
   pip install esptool
   ```

3. Connect the knob with a USB-C data cable. **The plug's orientation selects the chip**:
   one way round you reach the ESP32-S3 (`/dev/cu.usbmodem…` on a Mac, `/dev/ttyACM…`
   on Linux, a `COM` port on Windows), the other way the audio chip (`usbserial`, CH340).
   If you see the wrong one, flip the plug. If neither appears, switch the knob off and on.
   Below, replace `PORT` with your port.
4. **Back up the original firmware** (16 MB, takes a few minutes), so you can always go
   back:

   ```bash
   esptool --chip esp32s3 --port PORT read-flash 0 0x1000000 knob-original-backup.bin
   ```

5. **First install** (erases the knob's settings):

   ```bash
   esptool --chip esp32s3 --port PORT write-flash 0x0 a-jog-v0.3.0-alpha-full.bin
   ```

   **Updating** a knob that already runs A Jog (keeps Wi-Fi and all settings):

   ```bash
   esptool --chip esp32s3 --port PORT write-flash 0x20000 a-jog-v0.3.0-alpha-update.bin
   ```

6. The knob restarts and shows *A Jog* with the version. Continue with
   [Getting started](#getting-started).

To go back to the original firmware:

```bash
esptool --chip esp32s3 --port PORT write-flash 0 knob-original-backup.bin
```

---

## Building and flashing

The firmware is written in Rust on ESP-IDF 5.5. The build script is for macOS (zsh);
Linux works with small changes to the port name in `flash.sh`.

### 1. Back up the original firmware (recommended)

Connect the knob over USB-C. **The plug's orientation selects the chip**: one way round
you get the ESP32-S3 (`/dev/cu.usbmodem…` on a Mac), the other way the audio chip
(`usbserial`). Flip the plug if you see the wrong one. If neither appears,
switch the knob off and on with its switch.

```bash
esptool --chip esp32s3 --port /dev/cu.usbmodemXXXX read-flash 0 0x1000000 backup/factory_esp32s3_16MB.bin
```

### 2. Install the tools (once)

```bash
brew install cmake ninja
```

```bash
cargo install espup ldproxy
```

```bash
espup install --targets esp32s3 -f ~/export-esp.sh
```

You also need `esptool` (`pip install esptool`). `flash.sh` looks for it in
PlatformIO's folder by default; set `ESPTOOL=$(which esptool)` to use another one.

### 3. Build and flash

```bash
cd firmware && ./flash.sh
```

The first build downloads ESP-IDF and takes a while. Later builds take about a minute.

Other options:

```bash
cd firmware && ./flash.sh --bench    # logs the render cost of each screen, no Wi-Fi
```

```bash
cd firmware && ./flash.sh --dev      # accepts injected touch/knob input over USB, for testing
```

> [!CAUTION]
> Never use a `--dev` build while the knob is connected to a real machine: injected input
> can move it.

### Run it on your computer

The whole UI also runs in a window on your computer, with a fake machine:

```bash
cd sim && cargo run --release        # mouse = finger, scroll wheel = knob
```

```bash
cd ui && cargo test                  # unit, UI and protocol tests
```

### Restore the original firmware

```bash
esptool --chip esp32s3 --port /dev/cu.usbmodemXXXX write-flash 0 backup/factory_esp32s3_16MB.bin
```

---

## Safety behaviour

- The knob only jogs while the jog screen is showing, settled and not covered by a
  pop-up, and only once an axis has been selected there.
- Jogging is locked unless the machine reports *Idle*. Running jobs, hold, alarm, homing,
  tool change, inch mode, and stale or missing status all lock it and release the axis.
- The axis is released when you leave the screen, open settings, when the display dims,
  and after a set time without turning.
- The touch or turn that wakes the display does nothing else.
- A jog that cannot be sent within 350 ms is dropped, never sent late. At most about
  0.3 s of motion is queued ahead.
- Everything that moves the machine (home, tool change, go to, probing, *Unlock & Move*,
  continuing after a tool change) needs a **hold**, never a tap. It is sent once, and only
  if a fresh status read shows the machine in the expected state.
- Probing is locked during a job. Z height needs the 3D or the wired probe in the
  spindle, all other cycles the 3D probe.
- While an axis is selected the knob holds the machine's console connection, so another
  controller may be unable to connect at that moment.

Again: **this is not an emergency stop.**

---

## How it talks to the machine

The knob connects to the machine's TCP console (port 2222), like the Carvera
Controller does, and polls its status several times a second.

The machine announces itself about once a second by UDP broadcast (port 3333) with its
name and address. The knob uses that to list machines, to see when another program has
the console, and to follow its machine: a new name at the same address is a renamed
machine, the same name at a new address (once the old one has gone quiet) a moved one.
A name set by hand stays until the machine's own name changes.

Some access points stop passing broadcasts to 2.4 GHz devices while everything else keeps
working. Then neither side can look up the other's hardware address and every connection
times out. The knob remembers the machine's hardware address once connected and, when a
connection fails, sends its ARP request straight to it, so it still connects. Discovery,
"in use elsewhere" and following a moved machine still need the broadcasts.

| What | Command |
|---|---|
| Jog | `$J` (feed in mm/min on Community firmware; Makera's own firmware takes a share of the axis maximum, read with `M203.1`) |
| Home / tool change / calibrate | `$H`, `M6T<n>`, `M491` |
| Continue after a tool change | `M490.2` |
| Unlock | `$X` |
| Pause / resume / stop | `suspend`, `resume`, `abort`; feed hold `!` and release `~` |
| Feed / spindle override | `$F S` / `$O S` on Community 2.1+, `M220` / `M223` otherwise |
| Fans | `M811`/`M812` (spindle), `M801`/`M802` (power unit), read with `diagnose` |
| Go to | `M496.1` … `M496.5` |
| Probing | `M495 X Y O0 F0` (Z height), `M460`…`M469`, `M491`, as sent by the Community Controller |
| Vacuum | `M851 S<power>` / `M852`; automatic `M331.3` / `M332.3` (Community 2.2+) or `M331` / `M332`; read with `diagnose` |
| Light | `M821` / `M822` |

The machine does not report its tool list, so the knob reads the job file (the newest
file while idle, or the running one at a pause or tool change). It never reads files
while the machine is cutting.

The protocol was worked out from the public sources of
[MakeraInc/MakeraZ1Firmware](https://github.com/MakeraInc/MakeraZ1Firmware),
[Carvera-Community/Carvera_Controller](https://github.com/Carvera-Community/Carvera_Controller)
and [Kannix2005/ha-makera-z1](https://github.com/Kannix2005/ha-makera-z1). No code was
copied from them.

---

## Project layout

| Folder | What's in it |
|---|---|
| `ui/` | Everything that doesn't depend on the hardware: the software renderer, all screens, the machine protocol, and the tests |
| `firmware/` | The ESP32-S3 side: display DMA, touch, knob, haptics, Wi-Fi, battery, storage |
| `sim/` | The same UI in a desktop window with a fake machine, and the screenshot generator |
| `tools/drive.py` | Scripted input and screenshots for `--dev` builds |
| `docs/images/` | The pictures in this README |

Rendering is a dual-core, banded software rasteriser with anti-aliasing. The liquid
background is a small wave simulation.

---

## License

**[PolyForm Noncommercial 1.0.0](LICENSE.md).**

- ✅ Anyone may use, copy, modify and share this project for **personal, hobby, research,
  educational or other noncommercial purposes**. Charities, schools and public
  institutions may use it too.
- ❌ You may **not** use it for commercial purposes. For example, you may not sell it,
  sell knobs with it preinstalled, or include it in a paid product or service.
- If you share it or a modified version, include the license and the
  `Required Notice` line from [LICENSE.md](LICENSE.md).

Because commercial use is excluded, this is *source-available* rather than *open source*
in the OSI sense.

Third-party parts keep their own licenses:

- The **Outfit** typeface is under the SIL Open Font License (`ui/fonts/OFL.txt`).
- Camera decoding uses Espressif's **esp_new_jpeg**, downloaded at build time under its
  own license (Espressif chips only).
- Rust crates are under their own licenses.

Makera, Carvera and Z1 are trademarks of their respective owners and are used here only
to describe compatibility.
