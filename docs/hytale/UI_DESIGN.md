# Workspace UI

The implemented shell uses the fork's GPUI theme, existing sidebar and title controls, and the provided layout references. The original Minecraft page entities still provide instance cards, green launch actions, teal details actions, group navigation, search/filter controls, and animated Quickplay appearance.

| Sidebar width | Game navigation | Shared utilities |
| --- | --- | --- |
| 150–225 px | Game row and independent expand/collapse control. An indented list includes pages supported by that game. | Import, Syncing, and recent client instances appear as labels. Settings, report, Discord and the account entry stay at the bottom. |
| 64 px | Game icons in the rail. | Shared tools remain in the rail. Recent entries open in a menu. |

The sidebar has only these two layouts. Dragging its edge below 150 px snaps it to the rail, and dragging the rail outward snaps it back to 150 px. A width saved inside that gap by an earlier build moves to the nearer layout at startup. The resizing control retains the chosen width through window resize and app restart.

Every workspace page has a tab bar below the title bar with that game's pages (Quickplay, Instances, Servers, Discover and, for Minecraft, Skins), whichever sidebar layout is active. Buttons wrap when the window is narrow. Game selectors use Pandora's grass block for Minecraft and the Hytale "H" shield (`assets/images/hytale-icon.png`, cut out of the artwork the project owner supplied) for Hytale.

Sidebar game buttons restore the remembered page. The title dropdown preserves the current page kind when the target workspace supports it. For example, Minecraft Servers opens Hytale Servers. The rail tabs, sidebar, title selector and history use the same route mapping. Import, Syncing, Settings and Changelog preserve game context while open.

Minecraft Discover reuses both existing catalog pages. A provider selector switches between them, and the normal project and targeted install screens keep the existing route flow. The Hytale Discover preview lets users remember CurseForge or Modtale. The workspace explains that browsing and installation are in development. Hytale Quickplay links to official launcher installation help. Hytale Instances remains a preview. Servers manages local imports and shows live console output. The running server’s **Server account** menu controls sign-in, status, cancellation and credential storage. A short-lived code appears above the console; clicking it copies it. **Open Hytale** copies the code, shows "Copied!" for two seconds and opens the page from the server's `Visit:` line, only when that is a plain https page on `oauth.accounts.hytale.com` or `accounts.hytale.com` (otherwise Hytale's device verification page). The code never goes into the URL. The account button explains where Hytale sign-in takes place. Hide the preview in **Settings → Appearance → Sidebar**.

Hytale Servers follows Minecraft's Servers page: a **View** dropdown switches between cards and a list (saved separately from Minecraft's), each card has Start or Stop, **View** and a menu (open folder, backups, update or restore server files, delete), and with no servers the page explains what a server offers and offers **Add your first server**. **View** opens the server's page: a header with its state, version, address and **Backups** and **Server files** buttons; Start or Stop, Restart and Open folder in the title bar; and **Console**, **Mods** and **Settings** tabs. The Mods tab is laid out like Minecraft's content list, with search, sort, an enabled-first switch and files dropped straight onto the list. Settings saves from a bar at the bottom of the tab, with Revert.

Next UI work includes startup progress, content types and target selection, and game-specific setting groups. Route recent entries by the game and instance kind once the frontend receives Hytale instance IDs.
