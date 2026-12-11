# Workspace UI

The implemented shell uses the fork's GPUI theme, existing sidebar and title controls, and the provided layout references. The original Minecraft page entities still provide instance cards, green launch actions, teal details actions, group navigation, search/filter controls, and animated Quickplay appearance.

| Sidebar width | Game navigation | Shared utilities |
| --- | --- | --- |
| 150–225 px | Game row and independent expand/collapse control. An indented list includes pages supported by that game. | Import, Syncing, and recent client instances appear as labels. Settings, report, Discord and the account entry stay at the bottom. |
| 65–149 px | Game icons and active workspace links as icons with tooltips. | Import, Syncing, recents menu and footer remain reachable with icons. |
| 64 px | Game icons in the rail. Game-specific navigation moves below the title bar, where buttons can wrap. | Shared tools remain in the rail. Recent entries open in a menu. |

The resizing control retains the chosen width through window resize and app restart. Game selectors use Pandora's existing grass block for Minecraft and its neutral mountain icon for Hytale. The neutral icon avoids shipping someone else's launcher artwork.

Sidebar game buttons restore the remembered page. The title dropdown preserves the current page kind when the target workspace supports it. For example, Minecraft Servers opens Hytale Servers. The rail tabs, sidebar, title selector and history use the same route mapping. Import, Syncing, Settings and Changelog preserve game context while open.

Minecraft Discover reuses both existing catalog pages. A provider selector switches between them, and the normal project and targeted install screens keep the existing route flow. The Hytale Discover preview lets users remember CurseForge or Modtale. The workspace explains that browsing and installation are in development. Hytale Quickplay links to official launcher installation help. Hytale Instances remains a preview. Servers manages local imports and shows live console output. The running server’s **Server account** menu controls sign-in, status, cancellation and credential storage. A short-lived code appears above the console; clicking it copies it. **Open Hytale** copies the code, shows "Copied!" for two seconds and opens the page from the server's `Visit:` line, only when that is a plain https page on `oauth.accounts.hytale.com` or `accounts.hytale.com` (otherwise Hytale's device verification page). The code never goes into the URL. The account button explains where Hytale sign-in takes place. Hide the preview in **Settings → Appearance → Sidebar**.

Next UI work after real provider data exists includes Hytale cards and list mode, server properties, startup progress, content types and target selection, and game-specific setting groups. Route recent entries by the game and instance kind once the frontend receives Hytale instance IDs. Add Hytale card/list preferences with the functional lists.
