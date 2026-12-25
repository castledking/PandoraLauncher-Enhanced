# Custom themes

Open **Settings → Appearance → Theme → Open theme folder** and copy your `.json` files directly into that folder. Pandora refreshes the **Base theme** picker when files change. Each entry in the file's `themes` array appears under its own name. For example, `macos-classic.json` provides **macOS Classic Light** and **macOS Classic Dark**.

Existing GPUI Component theme packs work as-is. Theme names must be unique across packs. Built-in theme names take precedence if duplicated.

## Background colors

Add `background_effects` to each theme you want to customize. Keep your existing `colors` and other theme settings alongside it. The [JSON schema](theme-schema.json) lists the keys and accepts `#RRGGBB` or `#RRGGBBAA` colors.

```json
{
  "name": "My themes",
  "themes": [
    {
      "name": "After Hours",
      "mode": "dark",
      "background_effects": {
        "default": "#ad8bff",
        "retro_grid": "#ff64c4",
        "matrix_rain": "#57dbab"
      }
    }
  ]
}
```

**Appearance → Background → Effect Color** overrides the color for the selected effect and remembers it across restarts and theme changes. **Use Theme Color** clears that override. Pandora then uses the theme's color for that effect, its `default` effect color, or the theme's `base.blue`, in that order. **Plain Color** uses the theme backdrop.

## Launch button

Add `launch_button` next to `background_effects` to pick the color of the launch button on the Quickplay page. It's darkened to keep the white label readable. Without it, the button uses the theme's `default` effect color, or its `base.blue`.

```json
{
  "name": "After Hours",
  "mode": "dark",
  "launch_button": "#ff64c4"
}
```

## Themes for backgrounds

Every background image or MP4 video you choose for the launcher is kept in the backgrounds folder, which **Settings → Appearance → Theme → Open backgrounds folder** opens. Add a theme to the end of a file's name to use it whenever that background is showing:

- `sunset.gif.arcade` uses **Arcade Dusk**
- `rain.mp4.phosphor` uses **Phosphor Green**
- `clouds.png.After Hours` uses your own **After Hours**

Part of the theme's name is enough. The theme you picked under **Base theme** comes back with a background that doesn't bring its own. With **Random background** turned on, the launcher picks another background from the folder each time it starts, along with its theme.

## Included themes

**Arcade Dusk**, **Phosphor Green**, and **Solar Flare** are included. See the [bundled theme pack](../assets/themes/backgrounds.json) for more examples.
