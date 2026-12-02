# The panel

<img src="images/panel.png" width="416" alt="The panel with all six providers enabled">

The panel is a 344 pt wide popup that opens under the menu bar item on macOS
(and from the tray menu on Linux). It is a translucent sheet with a hairline
top edge, a fixed header and footer, and a scrolling list of provider cards.
It speaks Chinese or English (system language by default, switchable in the
settings); the examples below are the Chinese ones, the screenshot shows
Chinese labels.

The screenshot above has all six providers enabled, scrolled to the top; the
list continues below the window and scrolls.

## Anatomy

**Header.** The title, how long ago the data was refreshed (`刚刚`,
`3 分钟前`, `2 小时前`), the **刷新** button, which reads **刷新中** while a
batch is running, and the **置顶** button, which reads **已置顶** while the
panel is pinned. Dragging any blank part of the header moves the window; the
buttons still click.

**Cards.** One card per enabled provider, in a fixed order:

| Menu bar | Card |
| --- | --- |
| `ag` | Antigravity |
| `cc` | Claude Code |
| `cx` | Codex |
| `gk` | Grok Build |
| `gb` | Grok Bot |
| `oc` | OpenCode Go |

The large percentage on the right is the provider's tightest window — the one
that will run out first. Below it, each quota window gets a label, its own
percentage, a progress bar, and a reset time said in words (`1 天 21 小时后重置`,
`重置 11-16 08:00`, `已限流`, `当前不适用`; in English `resets in 1d 21h`,
`resets 11-16 08:00`). Countdowns are worked out when the card is drawn, so
they stay right even when a later fetch fails. Window labels are the same for
every provider: `会话`, `5 小时`, `滚动窗口`, `本周额度`, `本月额度`, plus the
provider's own qualifier (`3P 5 小时`, `本周额度 (all models)`). A final line
carries the plan, credits or the expiry of the login. When a fetch fails, the
card shows the error in red, keeps the last numbers it had, and offers
**重试** to run that one provider again (a fetch already running for it is
not started twice).

Quota labels and percentages use an explicit 18 pt line height, and reset
details use 16 pt. This leaves room for Chinese fallback fonts and pixel
rounding at fractional display scales inside the native text clipping box.

**Footer.** The enabled provider shortcuts (`ag · cc · cx · gk · gb · oc`),
which open the settings, and **退出**. When a newer release is known, its
version shows beside them.

**Settings.** The shortcuts open a page where every provider has two
switches: **面板** for the panel, **菜单栏** for the menu bar (all enabled
providers by default). Below them are the language (system, 中文, English),
a launch-at-login switch, and the two optional alerts: **低额度提醒** when
any of a provider's windows falls under 15% (the same rule as the menu bar's
red dot), and **恢复提醒** when its five-hour (or session, or rolling) window
is back to full. Each fires once per crossing. The window scrolls, so the page fits a small panel.

**First moments.** Before the first answer the list shows a skeleton with
`正在读取额度…`; when no provider is on (or none is signed in), it shows a
short guide with the providers as switches, so there is always a way back in.

## Color

| Remaining | Bar | Percentage |
| --- | --- | --- |
| 40–100% | Blue | Normal text |
| 15–39% | Amber | Normal text |
| 0–14% | Red | Red |
| Not applicable | Muted | Muted |

In the screenshot, Antigravity's weekly window is at 12% and reads red;
everything else is healthy blue.

## Size and scrolling

The window opens 344 pt wide and as tall as one 184 pt row per enabled
provider, plus 104 pt of chrome, clamped to 220–656 pt. With three or more
providers it opens 656 pt tall; content that does not fit scrolls inside the
sheet while the header and footer stay put.

The panel is resizable from any edge or corner, down to 280 × 220 pt. Its
contents follow the size: each card keeps a 240 pt basis and wraps into a
second (or third) column when the window is wide enough, and the progress
bars take a fraction of their card, so a wider panel reads side by side
instead of leaving empty space. The size you leave it at is saved in the
config file (`panel`) and used the next time it opens; the provider rows are
the fallback until you have resized it once.

## Behaviour

- Opening the panel never fetches. It shows what is already in memory, so it
  appears instantly.
- On macOS, a second click on the tray item, a click in another app, or Escape
  closes it; the window's memory is released. Under GNOME, the tray label opens
  a menu and its **面板** item opens the panel.
- On Linux, clicking another app leaves the panel open at its dragged position,
  including on another monitor. This also applies after unpinning. Escape or
  a second tray click still closes an unpinned panel; reopening lets the window
  manager place a new window, since the GTK backend cannot restore coordinates.
- Moving the Linux panel between display scales reapplies pixel alignment to
  its content, including fractional scales, without resizing or reopening it.
- Data refreshes at launch, every five minutes, with the **刷新** button, or
  from the tray's **刷新** item. A provider turned back on refreshes right away.
- **置顶** pins the panel: it stays above other windows and outside clicks
  no longer dismiss it; clicking the tray icon brings it forward instead.
  Escape still closes it, and pressing **已置顶** releases the pin.
- `QUOTA_BAR_PIN_PANEL=1` opens the panel pinned for screenshots.
