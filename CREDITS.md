# Credits

XboxRumble is GPL-3.0-or-later (see [LICENSE](LICENSE)). It is built from the work of the
people and projects below. Thank you all.

## Where the code comes from

- **Darner** by TrustNo1, `git.gtahub.st/TrustNo1/Darner` (GPL-3.0-or-later): the original
  XboxRumble mod this project grew from, and its Xbox impulse trigger feedback.
  - `src/impulse.rs`: the vehicle feedback model of Darner `f37cfa5`, as adapted in the
    LarpMoreBetter port; the wheel slip, the eased feedback (`eased`, `follow`) and the
    wheel gains with their defaults updated to Darner `49ed215`
    (`crates/darner-hle/src/impulse.rs`).
  - `src/impulse/wheels.rs`: from Darner `49ed215`
    (`crates/darner-hle/src/impulse/wheels.rs`); here wheelspin asks more evidence.
  - `src/vehicle.rs`: the parts of Darner `49ed215`'s `crates/darner-hle/src/vehicle.rs`
    that find the player's vehicle; its reads changed to `ReadProcessMemory`.
  - `src/weapon.rs`: the shot detection: the functions and offsets of build 1.0.2.1
    (`is_ped_shooting`, `get_ped_weapons`, `get_ped_weapon_mgr`, `get_current_weapon`, the
    active weapon slot, the weapon's next-shot time and its clips) from Darner's co-op (`crates/darner-coop/rvas-1.0.2.1.json`)
    and the way a shot is seen from its `detect_weapon_shot_rising_edge`,
    `should_detect_coop_clip_shot_edge` and `read_weapon_clip_counts`
    (`crates/darner-coop/src/hook.rs`).
  - `src/scripthook.rs`: the script update hook, the call context layout and the way script
    function handlers are recognised, moved out of the impulse code.
- **ImpulseTriggersVI** by okone1995, `github.com/okone1995/ImpulseTriggersVI`, commit
  `5256d9d` (GPL-3.0), which Darner's impulse triggers come from: the vehicle feedback model
  and its defaults, the script functions it reads and the way their handlers are recognised.
  From its version 0.2.0 (GPL-3.0-or-later): how the wheels are read, the rules for their
  slip and the feedback it gives.
  - `src/pause.rs`: the pause check, from its commit `00aeb62` ("Fix pause/map LT haptics"):
    the game's "is paused" function and the flag it tests.
  - Its call context layout is adapted there from **gta6master** (MIT, see below).
  - Its wheel reading and slip rules are adapted there from **DriveLab** (MIT, see below).
- **LarpMoreBetter** 0.7.0 Hotfix 2 (GPL-3.0-or-later): `vendor/larp-loader`, the call-site
  and entry hooks (`callhook.rs`) and the allocation helpers they use (`tls.rs`).
- **x3GPS** 0.4.0 by Alexr03, `github.com/Alexr03/x3GPS`: in `src/official.rs`, a title
  image larger than build 1.0.2.1's is taken for it when that build's code is where it
  belongs, as x3GPS's `title_base` does. The larger converted copies of LarpMoreBetter 0.9
  and Tequila 0.7 were found by igorfradi.
- The ids of the Xbox Series X|S controller (`045E:0B12`, `045E:0B13`) are the ones SDL
  lists for it.

## This version

Made by **jeneverbessen**: the SDL3 rumble hooks for current launchers, finding the title by
its code, the settings menu, the Series X|S controller check, the game's own trigger rumble
and the safe vehicle reads, and the shooting kick in the right trigger.

## MIT notices

These parts reach XboxRumble through ImpulseTriggersVI and Darner. Their notice:

### gta6master

Copyright (c) 2026 gta6master contributors

### DriveLab

Copyright (c) 2026 DriveLab contributors

Both under the MIT License:

> Permission is hereby granted, free of charge, to any person obtaining a copy of this
> software and associated documentation files (the "Software"), to deal in the Software
> without restriction, including without limitation the rights to use, copy, modify, merge,
> publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons
> to whom the Software is furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all copies or
> substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED,
> INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR
> PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE
> FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
> OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
> DEALINGS IN THE SOFTWARE.
