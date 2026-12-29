# XboxRumble

Better rumble for an **Xbox Series X|S controller** in Vice The Game (build 1.0.2.1)
on PC launchers such as **LarpMoreBetter 0.9** and **Tequila 0.8**.

- **Grips:** the game's own rumble, at a strength you choose.
- **Impulse triggers:** driving feedback in the triggers, from the car's own wheels:
  wheelspin, sliding sideways, ABS when the wheels lock, a brake hum, gear shifts, engine
  damage, impacts and landings. The game's own trigger rumble is passed on too, where the
  launcher sends it.
- **Shooting:** a short kick in the right trigger for every shot, automatic weapons
  included, on foot and in a vehicle.
- **Settings menu in the game:** press **View (Select) + B** to change every setting with
  the D-pad while you play. Changes are saved at once.

It is a `.dll` mod that the launcher loads. It does not change any game files.

## Requirements

- Vice The Game, build **1.0.2.1**, on a launcher that loads `.dll` mods from a
  `mods` folder and reads controllers through **SDL3** (LarpMoreBetter 0.9, Tequila 0.8)
  or **XInput** (Vodka continued 1.1).
- An **Xbox Series X|S controller** (USB, Xbox Wireless or Bluetooth), and no other
  controller connected. With another controller, or two, the mod stays out of the way and
  the game's own rumble works as usual. Set `SERIES_ONLY = 0` to use any Xbox-type pad.
- For the menu: the game in **borderless** or **windowed** mode (the menu is a small
  window above the game, which Windows does not draw over exclusive fullscreen).

On another game build the grips still work; the driving effects and the shooting kick
need build 1.0.2.1.

## Installing

1. Download `xbox_rumble.dll` and `XboxRumble.ini` from the
   [Releases](../../releases) page.
2. Put both in your launcher's **`mods`** folder.
3. Start the game. The mod writes `logs\XboxRumble.log` beside the `mods` folder.

## The settings menu

| Button | Does |
|---|---|
| **View (Select) + B** | Open or close the menu |
| **D-pad ↑ ↓** | Pick a setting |
| **D-pad ← →** | Change it (hold to keep going) |
| **B** | Close the menu |

While the menu is open the game sees the controller as idle, so the D-pad and B do not
steer or shoot in the game. The press of View + B that opens the menu can still reach
the game, so open it where that does no harm (in a pause menu, for instance).

## Settings (`XboxRumble.ini`)

All settings can also be changed in the menu. The file is read again whenever it changes,
so there is no need to restart the game.

| Setting | Range | Default | What it does |
|---|---|---|---|
| `LARP_RUMBLE_GAIN` | 0 – 3 | 1.00 | Strength of the game's rumble in the grips |
| `TRIGGER_GAIN` | 0 – 1 | 1.00 | Strength of everything in the triggers |
| `VEHICLE_GAIN` | 0 – 2 | 1.00 | Strength of all driving effects together |
| `WHEELS` | 0 / 1 | 1 | Read the wheels' own slip (1) or estimate it from the car's speed (0) |
| `WHEEL_DRIVE_GAIN` | 0 – 1 | 0.55 | Wheelspin (right trigger) |
| `WHEEL_SIDE_GAIN` | 0 – 1 | 0.35 | Sliding sideways (right trigger) |
| `WHEEL_ABS_GAIN` | 0 – 1 | 0.35 | ABS when the wheels lock (left trigger) |
| `BRAKE_GAIN` | 0 – 1 | 0.14 | A light hum while braking (left trigger) |
| `SHIFT_GAIN` | 0 – 1 | 0.28 | A short tick on each upshift (right trigger) |
| `DAMAGE_GAIN` | 0 – 1 | 0.22 | Pulsing under throttle with a damaged engine (right trigger) |
| `IMPACT_GAIN` | 0 – 1 | 0.60 | A jolt in a crash (both triggers) |
| `LANDING_GAIN` | 0 – 1 | 0.55 | A jolt when landing a jump (both triggers) |
| `SHOOT_GAIN` | 0 – 1 | 0.70 | A kick for each shot (right trigger); 0 turns shot detection off |
| `ABS_GAIN` | 0 – 1 | 0.25 | ABS, when the wheels cannot be read |
| `LAUNCH_GAIN` | 0 – 1 | 0.45 | Launching from standstill, when the wheels cannot be read |
| `DRIFT_GAIN` | 0 – 1 | 0.55 | Drifting, when the wheels cannot be read |
| `SERIES_ONLY` | 0 / 1 | 1 | Only use an Xbox Series X|S controller (1) or any Xbox-type pad (0) |
| `DEBUG_OVERLAY` | 0 / 1 | 0 | Show the debug overlay (see below) |

Text after `#` is a comment. A line without `=` makes the mod ignore the file until it is
fixed.

## Debug overlay

Turn on "Debug overlay" in the menu (or `DEBUG_OVERLAY = 1`) to see, at the top right of
the screen, what goes to the four motors and, for each trigger, every effect and how
strong it is right now. On one trigger only the strongest effect counts; it is marked
with ▶. The levels include `VEHICLE_GAIN` and `TRIGGER_GAIN`, so they compare with what
is sent. Like the menu it needs a borderless or windowed game.

## The log

`logs\XboxRumble.log` shows what the mod found, for example:

```
Game title: larp-image-… (0xB545000 bytes), build 1.0.2.1: vehicle effects on.
Hooked: XInputSetState, XInputGetState, SDL_RumbleGamepad, SDL_RumbleJoystick, …
Controller 045E:0B13 (Xbox Series X|S), Series X|S only: true. In use: true.
```

If rumble does not work, the log is the first place to look, and the thing to attach to
an issue.

## Building

You need Rust (the 2024 edition) on Windows, with the MSVC toolchain.

```
cargo build --release
```

The mod is `target\release\xbox_rumble.dll`. `vendor\larp-loader` is part of the source and
needed for the build.

## How it works

- The mod hooks the rumble the launcher sends: XInput's `XInputSetState`, and SDL3's
  `SDL_RumbleGamepad`, `SDL_RumbleJoystick` and their trigger versions once the launcher
  loads SDL3. It keeps what the game asks for and drives all four motors of the
  controller itself through Windows.Gaming.Input.
- It finds the game in memory by its size, or by its code for the larger copies that
  newer launchers run. Before it hooks the game's script update it checks the code there
  (the entry bytes and six script function signatures); any other build is left alone.
- After each script update it reads the player's vehicle and its wheels and works out the
  trigger feedback. Every read of the game's memory is a checked one, so a vehicle that
  goes away cannot crash the game.
- For shots it watches the weapon in hand: each time its clip loses a round, a round was
  fired (a reload or another weapon is no shot). It also watches the weapon's next-shot
  time and asks the game's own `is_ped_shooting`. Those functions are
  only called once the build is verified and their address holds code.
- In the pause menu and on the map the triggers get no driving feedback: LT and RT zoom
  the map there. The mod reads the game's pause flag, found through a function whose
  code it checks first (from ImpulseTriggersVI).
- While the settings menu is open, `XInputGetState`, `SDL_GetGamepadButton` and
  `SDL_GetGamepadAxis` answer "not pressed" and "centred" to the game.

## Credits and licence

XboxRumble grew from the XboxRumble mod of **Darner** by TrustNo1, whose impulse triggers
come from **ImpulseTriggersVI** by okone1995. It also uses code from **LarpMoreBetter** and
an idea from **x3GPS** by Alexr03. This version is by **jeneverbessen**. The full list, with
the licences and notices, is in [CREDITS.md](CREDITS.md).

Licensed under the **GNU General Public License v3.0 or later**: see [LICENSE](LICENSE).

This is a fan project. It is not made by, endorsed by or affiliated with Rockstar Games,
Take-Two Interactive or Microsoft.
