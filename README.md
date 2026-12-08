# Maple Launcher

Dock / launcher nativo en Rust para Hyprland (`wlr-layer-shell` + `wl_shm` + `pangocairo` + `librsvg` + `sqlite3`).

## Características

- Arranque instantáneo vía daemon residente sobre socket Unix (`$XDG_RUNTIME_DIR/maple-launcher.sock`) con consumo mínimo (~5–15 MB PSS en reposo, sin dependencias de Qt/QML/GPU).
- Aislamiento de aplicaciones lanzadas en `app.slice` mediante `systemd-run --user --collect`.
- Historial de frecuencia compatible con `~/.local/state/caelestia/apps.sqlite`.
- Hereda tema Material 3 (`~/.local/state/quickshell/user/generated/material_colors.scss`), transparencia (`~/.config/illogical-impulse/config.json`) y opciones de `~/.config/caelestia/shell.json` con recarga automática vía `inotify`.
- Modos integrados (`>calc` con `qalc`, `>wallpaper` con `switchwall.sh`, acciones de sesión y prefijos `@i/@c/@d/@e/@w/@g/@k/@t`).

## Instalación

```bash
chmod +x install.sh
./install.sh
```

## Uso en Hyprland (`custom/keybinds.lua`)

```lua
hl.bind("SUPER + D", hl.dsp.exec_cmd("/home/maple/.local/bin/maple-launcher toggle"),
    { description = "App: Launcher" })
```
