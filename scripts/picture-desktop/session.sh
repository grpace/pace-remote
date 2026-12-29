#!/usr/bin/env bash
# Runs inside the container as the user "you" (scripts/picture-desktop.sh
# starts it): copies the example home in, writes the desktop's settings,
# and starts the panel, the desktop, a file manager, a text editor and a
# browser, placed for a picture.
#
# Environment: THEME (light or dark), LAYOUT (browse, edit or photos),
# SCALE (how large everything is drawn, 1 unless set), CLOCK (what the
# clock says; empty: the time), DISPLAY.
set -euo pipefail

theme="${THEME:-light}"
layout="${LAYOUT:-browse}"
scale="${SCALE:-1}"
clock="${CLOCK:-%a %b %-d  %H:%M}"
by() { awk -v n="$1" -v s="$scale" 'BEGIN { printf "%d", n * s + 0.5 }'; }
cp -a /scene/home/. "$HOME/"
export XDG_RUNTIME_DIR="/tmp/run-you" XDG_CURRENT_DESKTOP=XFCE XDG_SESSION_TYPE=x11
export NO_AT_BRIDGE=1 GTK_A11Y=none MOZ_ENABLE_WAYLAND=0 LIBGL_ALWAYS_SOFTWARE=1
export MOZ_CRASHREPORTER_DISABLE=1
# shellcheck disable=SC2174 # only the runtime folder itself is private
mkdir -p -m 700 "$XDG_RUNTIME_DIR"

# The size of the monitor at the top left, which has the bar and the dock
# (on a display with several monitors), or the whole screen's.
W=$(xrandr 2>/dev/null | awk '/ connected/ { for (i = 3; i <= 4; i++) if ($i ~ /^[0-9]+x[0-9]+\+0\+0$/) { split($i, s, "[x+]"); print s[1] " " s[2]; exit } }')
[ -n "$W" ] || W=$(xdpyinfo 2>/dev/null | awk '/dimensions:/ { split($2, s, "x"); print s[1] " " s[2] }')
read -r W H <<<"${W:-}" || true
[ -n "${W:-}" ] || { W=1920; H=1080; }

# The display as wide as a person at that scale sees it.
wide=$(awk -v w="$W" -v s="$scale" 'BEGIN { printf "%d", w / s }')

if [ "$theme" = dark ]; then
  gtk=adw-gtk3-dark icons=Papirus wm=Arc-Dark prefer=1 ink='#eceef3'
  bar='0.110000;0.120000;0.150000;0.880000' dock='0.140000;0.150000;0.190000;0.800000'
else
  gtk=adw-gtk3 icons=Papirus wm=Arc-Lighter prefer=0 ink='#1d2433'
  bar='0.980000;0.980000;0.990000;0.880000' dock='0.970000;0.970000;0.985000;0.720000'
fi
# The title bars drawn larger, when picture-desktop.sh made some.
[ ! -d "$HOME/.themes/$wm-Scaled" ] || wm="$wm-Scaled"

conf="$HOME/.config/xfce4/xfconf/xfce-perchannel-xml"
mkdir -p "$conf" "$HOME/.config/xfce4/panel" "$HOME/.config/gtk-3.0"

rgba() { # "r;g;b;a" -> four <value> lines
  local IFS=';' v
  for v in $1; do echo "      <value type=\"double\" value=\"$v\"/>"; done
}

cat >"$conf/xsettings.xml" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<channel name="xsettings" version="1.0">
  <property name="Net" type="empty">
    <property name="ThemeName" type="string" value="$gtk"/>
    <property name="IconThemeName" type="string" value="$icons"/>
    <property name="EnableEventSounds" type="bool" value="false"/>
  </property>
  <property name="Xft" type="empty">
    <property name="Antialias" type="int" value="1"/>
    <property name="Hinting" type="int" value="1"/>
    <property name="HintStyle" type="string" value="hintslight"/>
    <property name="RGBA" type="string" value="none"/>
    <property name="DPI" type="int" value="$(by 96)"/>
  </property>
  <property name="Gtk" type="empty">
    <property name="FontName" type="string" value="Inter 10"/>
    <property name="MonospaceFontName" type="string" value="Noto Sans Mono 10"/>
    <property name="CursorThemeName" type="string" value="Adwaita"/>
    <property name="CursorThemeSize" type="int" value="$(by 24)"/>
    <property name="DialogsUseHeader" type="bool" value="false"/>
  </property>
</channel>
EOF

cat >"$conf/xfwm4.xml" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<channel name="xfwm4" version="1.0">
  <property name="general" type="empty">
    <property name="theme" type="string" value="$wm"/>
    <property name="title_font" type="string" value="Inter Semi-Bold 10"/>
    <property name="title_alignment" type="string" value="center"/>
    <property name="button_layout" type="string" value="O|HMC"/>
    <property name="use_compositing" type="bool" value="true"/>
    <property name="vblank_mode" type="string" value="off"/>
    <property name="show_frame_shadow" type="bool" value="true"/>
    <property name="show_popup_shadow" type="bool" value="true"/>
    <property name="workspace_count" type="int" value="1"/>
    <property name="placement_ratio" type="int" value="100"/>
  </property>
</channel>
EOF

# xfdesktop names the monitor by its output: Xvnc's is VNC-0, and every
# output the server has gets one, so a monitor lit later has it too.
backdrop() {
  local m
  for m in monitorVNC-0 monitor0 monitorscreen $(xrandr 2>/dev/null | awk '/connected/ && $1 != "VNC-0" { print "monitor" $1 }'); do
    cat <<EOF
      <property name="$m" type="empty">
        <property name="workspace0" type="empty">
          <property name="color-style" type="int" value="0"/>
          <property name="image-style" type="int" value="5"/>
          <property name="last-image" type="string" value="$HOME/.local/share/backgrounds/scene.png"/>
        </property>
      </property>
EOF
  done
}
cat >"$conf/xfce4-desktop.xml" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<channel name="xfce4-desktop" version="1.0">
  <property name="backdrop" type="empty">
    <property name="screen0" type="empty">
$(backdrop)
    </property>
  </property>
  <property name="desktop-icons" type="empty">
    <property name="style" type="int" value="2"/>
    <property name="icon-size" type="uint" value="$(by 52)"/>
    <property name="tooltip-size" type="double" value="$(by 64)"/>
    <property name="show-thumbnails" type="bool" value="true"/>
    <property name="show-hidden-files" type="bool" value="false"/>
    <property name="file-icons" type="empty">
      <property name="show-home" type="bool" value="true"/>
      <property name="show-filesystem" type="bool" value="false"/>
      <property name="show-removable" type="bool" value="false"/>
      <property name="show-trash" type="bool" value="true"/>
      <property name="show-network-volumes" type="bool" value="false"/>
      <property name="show-device-volumes" type="bool" value="false"/>
      <property name="show-unknown-volumes" type="bool" value="false"/>
    </property>
  </property>
  <property name="desktop-menu" type="empty">
    <property name="show" type="bool" value="false"/>
  </property>
</channel>
EOF

# A top bar (the menu and the clock) and a dock of pinned apps at the bottom.
cat >"$conf/xfce4-panel.xml" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<channel name="xfce4-panel" version="1.0">
  <property name="configver" type="int" value="2"/>
  <property name="panels" type="array">
    <value type="int" value="1"/>
    <value type="int" value="2"/>
    <property name="dark-mode" type="bool" value="$([ "$prefer" = 1 ] && echo true || echo false)"/>
    <property name="panel-1" type="empty">
      <property name="position" type="string" value="p=6;x=0;y=0"/>
      <property name="length" type="double" value="100"/>
      <property name="position-locked" type="bool" value="true"/>
      <property name="size" type="uint" value="$(by 30)"/>
      <property name="icon-size" type="uint" value="$(by 16)"/>
      <property name="background-style" type="uint" value="1"/>
      <property name="background-rgba" type="array">
$(rgba "$bar")
      </property>
      <property name="plugin-ids" type="array">
        <value type="int" value="1"/>
        <value type="int" value="2"/>
        <value type="int" value="3"/>
        <value type="int" value="4"/>
      </property>
    </property>
    <property name="panel-2" type="empty">
      <property name="position" type="string" value="p=10;x=0;y=0"/>
      <property name="length" type="double" value="1"/>
      <property name="length-adjust" type="bool" value="true"/>
      <property name="position-locked" type="bool" value="true"/>
      <property name="size" type="uint" value="$(by 60)"/>
      <property name="icon-size" type="uint" value="$(by 44)"/>
      <property name="background-style" type="uint" value="1"/>
      <property name="background-rgba" type="array">
$(rgba "$dock")
      </property>
      <property name="plugin-ids" type="array">
        <value type="int" value="5"/>
      </property>
    </property>
  </property>
  <property name="plugins" type="empty">
    <property name="plugin-1" type="string" value="whiskermenu"/>
    <property name="plugin-2" type="string" value="separator">
      <property name="expand" type="bool" value="true"/>
      <property name="style" type="uint" value="0"/>
    </property>
    <property name="plugin-3" type="string" value="clock">
      <property name="mode" type="uint" value="2"/>
      <property name="digital-layout" type="uint" value="3"/>
      <property name="digital-time-format" type="string" value="$clock"/>
      <property name="tooltip-format" type="string" value="$clock"/>
      <property name="digital-time-font" type="string" value="Inter Semi-Bold 10"/>
    </property>
    <property name="plugin-4" type="string" value="separator">
      <property name="expand" type="bool" value="true"/>
      <property name="style" type="uint" value="0"/>
    </property>
    <property name="plugin-5" type="string" value="docklike"/>
  </property>
</channel>
EOF

cat >"$HOME/.config/xfce4/panel/whiskermenu-1.rc" <<EOF
button-title=Apps
button-icon=view-app-grid-symbolic
show-button-title=true
show-button-icon=true
EOF
cat >"$HOME/.config/xfce4/panel/docklike-5.rc" <<EOF
[user]
noWindowsListIfSingle=true
onlyDisplayVisible=false
indicatorStyle=1
indicatorOrientation=0
pinned=/usr/share/applications/thunar.desktop;/usr/share/applications/org.mozilla.firefox.desktop;/usr/share/applications/org.xfce.mousepad.desktop;/usr/share/applications/xfce4-terminal.desktop;
EOF

# The file manager's own sizes: the nearest it has.
zoom=$(awk -v s="$scale" -v small="$([ "$wide" -lt 1500 ] && echo 1 || echo 1.5)" 'BEGIN {
  z = s * small * 100
  print "THUNAR_ZOOM_LEVEL_" (z < 125 ? 100 : z < 175 ? 150 : z < 225 ? 200 : z < 275 ? 250 : z < 350 ? 300 : 400) "_PERCENT" }')
cat >"$conf/thunar.xml" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<channel name="thunar" version="1.0">
  <property name="last-view" type="string" value="ThunarIconView"/>
  <property name="last-icon-view-zoom-level" type="string" value="$zoom"/>
  <property name="last-statusbar-visible" type="bool" value="false"/>
  <property name="last-menubar-visible" type="bool" value="false"/>
  <property name="last-separator-position" type="int" value="$(by 180)"/>
  <property name="last-show-hidden" type="bool" value="false"/>
  <property name="misc-thumbnail-mode" type="string" value="THUNAR_THUMBNAIL_MODE_ALWAYS"/>
  <property name="misc-remember-geometry" type="bool" value="false"/>
  <property name="hidden-bookmarks" type="array">
    <value type="string" value="network:///"/>
    <value type="string" value="computer:///"/>
  </property>
</channel>
EOF

cat >"$HOME/.config/gtk-3.0/settings.ini" <<EOF
[Settings]
gtk-application-prefer-dark-theme=$prefer
gtk-theme-name=$gtk
gtk-icon-theme-name=$icons
gtk-font-name=Inter 10
EOF
cat >"$HOME/.config/gtk-3.0/bookmarks" <<EOF
file://$HOME/Documents Documents
file://$HOME/Downloads Downloads
file://$HOME/Pictures Pictures
file://$HOME/Music Music
EOF
# The bars without borders, their labels in the theme's ink.
cat >"$HOME/.config/gtk-3.0/gtk.css" <<EOF
.xfce4-panel.background { border: none; }
.xfce4-panel.background, .xfce4-panel.background label, .xfce4-panel.background button,
#whiskermenu-button, #whiskermenu-button label, #clock-button, #clock-button label { color: $ink; }
EOF

# A fresh browser profile that opens the recipe page and nothing else.
profile="$HOME/.mozilla/firefox/scene"
mkdir -p "$profile"
cat >"$profile/user.js" <<EOF
user_pref("browser.aboutwelcome.enabled", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("startup.homepage_welcome_url", "");
user_pref("startup.homepage_welcome_url.additional", "");
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("datareporting.policy.dataSubmissionPolicyBypassNotification", true);
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("termsofuse.bypassNotification", true);
user_pref("browser.tabs.inTitlebar", 1);
user_pref("browser.tabs.firefox-view", false);
user_pref("sidebar.revamp", false);
user_pref("sidebar.verticalTabs", false);
user_pref("browser.toolbars.bookmarks.visibility", "never");
user_pref("identity.fxaccounts.enabled", false);
user_pref("identity.fxaccounts.toolbar.enabled", false);
user_pref("browser.translations.automaticallyPopup", false);
user_pref("browser.translations.enable", false);
user_pref("browser.download.autohideButton", true);
user_pref("extensions.pocket.enabled", false);
user_pref("app.normandy.enabled", false);
user_pref("app.update.auto", false);
user_pref("gfx.webrender.software", true);
user_pref("layout.css.devPixelsPerPx", "$(awk -v s="$scale" -v z="$([ "$wide" -lt 1500 ] && echo 0.8 || echo 1.0)" 'BEGIN { print s * z }')");
user_pref("browser.display.os-zoom-behavior", 0);
user_pref("browser.tabs.crashReporting.sendReport", false);
user_pref("browser.sessionstore.resume_from_crash", false);
user_pref("browser.urlbar.suggest.trending", false);
user_pref("browser.newtabpage.activity-stream.feeds.topsites", false);
user_pref("browser.ml.chat.enabled", false);
user_pref("browser.ml.enable", false);
user_pref("ui.systemUsesDarkTheme", $prefer);
user_pref("layout.css.prefers-color-scheme.content-override", 1);
user_pref("extensions.activeThemeID", "$([ "$prefer" = 1 ] && echo firefox-compact-dark@mozilla.org || echo firefox-compact-light@mozilla.org)");
user_pref("browser.uiCustomization.state", "{\"placements\":{\"widget-overflow-fixed-list\":[],\"unified-extensions-area\":[],\"nav-bar\":[\"back-button\",\"forward-button\",\"stop-reload-button\",\"urlbar-container\",\"downloads-button\"],\"toolbar-menubar\":[\"menubar-items\"],\"TabsToolbar\":[\"tabbrowser-tabs\",\"new-tab-button\",\"alltabs-button\"],\"PersonalToolbar\":[\"personal-bookmarks\"]},\"seen\":[],\"dirtyAreaCache\":[],\"currentVersion\":23,\"newElementCount\":0}");
EOF

# Thumbnails for the photos only: the example PDFs and spreadsheets would
# show as blank pages.
mkdir -p "$HOME/.config/tumbler"
awk '/^\[/ { s = $0 } /^Disabled=/ && (s ~ /Poppler|Odf/) { $0 = "Disabled=true" } { print }' \
  /etc/xdg/tumbler/tumbler.rc >"$HOME/.config/tumbler/tumbler.rc"

xsetroot -cursor_name left_ptr
xfsettingsd --no-daemon >/dev/null 2>&1 &
sleep 0.5
xfwm4 >/dev/null 2>&1 &
# The dock lists every window there is when it starts: start it once the
# window manager's own windows are settled.
for _ in $(seq 50); do
  xprop -root _NET_SUPPORTING_WM_CHECK 2>/dev/null | grep -q 'window id' && break
  sleep 0.1
done
sleep 1
# Thunar's own process, before anything asks the session bus for a file
# manager: one the bus starts is named so the dock can't match it to its
# pinned icon, and shows as a gear beside it.
thunar --daemon >/dev/null 2>&1 &
sleep 0.5
xfdesktop >/dev/null 2>&1 &
xfce4-panel >/dev/null 2>&1 &
sleep 1

# Waits for a window whose name matches, then places it.
place() { # NAME-REGEX X Y W H
  local id=""
  for _ in $(seq 150); do
    id="$(xdotool search --onlyvisible --name "$1" 2>/dev/null | tail -1)" && [ -n "$id" ] && break
    sleep 0.2
  done
  [ -n "$id" ] || { echo "no window like $1" >&2; return 0; }
  # Firefox opens maximized on a small screen the first time.
  xdotool windowstate --remove MAXIMIZED_VERT --remove MAXIMIZED_HORZ "$id" 2>/dev/null || true
  xdotool windowsize "$id" "$4" "$5" windowmove "$id" "$2" "$3"
  echo "$id"
}

page="$HOME/Documents/Trip to the Coast/plan.html"
[ "$layout" != photos ] || page="$HOME/Pictures/photos.html"
firefox --no-remote --profile "$profile" "file://${page// /%20}" >/dev/null 2>&1 &
sleep 1
# The file manager shows the photos while browsing, and the documents
# beside the text editor.
folder=Pictures
[ "$layout" = edit ] && folder=Documents
if [ "$layout" != photos ]; then
  thunar "$HOME/$folder" >/dev/null 2>&1 &
  mousepad "$HOME/Documents/Garden Plan.txt" >/dev/null 2>&1 &
fi

# Positions as fractions of the screen, clear of the desktop's icons on the
# left, the top bar and the dock. Twice: Firefox sizes itself once more
# after its first window shows.
px() { awk -v a="$1" -v b="$2" 'BEGIN { printf "%d", a * b }'; }
left=$(px "$W" 0.085)
[ "$left" -ge "$(by 130)" ] || left=$(by 130)
arrange() {
  if [ "$layout" = photos ]; then
    order=$(place 'Mozilla Firefox' "$left" "$(by 58)" "$(($(px "$W" 0.955) - left))" "$(px "$H" 0.80)")
  elif [ "$layout" = edit ]; then
    ff=$(place 'Mozilla Firefox' "$left" "$(by 46)" "$(px "$W" 0.55)" "$(px "$H" 0.42)")
    th=$(place '^Documents - Thunar' "$((left + $(by 30)))" "$(px "$H" 0.50)" "$(px "$W" 0.42)" "$(px "$H" 0.38)")
    mp=$(place 'Garden Plan' "$(px "$W" 0.50)" "$(px "$H" 0.14)" "$(px "$W" 0.46)" "$(px "$H" 0.70)")
    order="$ff $th $mp"
  elif [ "$wide" -lt 1500 ]; then
    # A small screen: the browser takes more of it.
    mp=$(place 'Garden Plan' "$(px "$W" 0.56)" "$(by 60)" "$(px "$W" 0.40)" "$(px "$H" 0.36)")
    ff=$(place 'Mozilla Firefox' "$left" "$(by 52)" "$(px "$W" 0.66)" "$(px "$H" 0.80)")
    th=$(place '^Pictures - Thunar' "$(px "$W" 0.48)" "$(px "$H" 0.42)" "$(px "$W" 0.48)" "$(px "$H" 0.44)")
    order="$mp $ff $th"
  else
    mp=$(place 'Garden Plan' "$(px "$W" 0.62)" "$(by 60)" "$(px "$W" 0.32)" "$(px "$H" 0.42)")
    ff=$(place 'Mozilla Firefox' "$left" "$(by 52)" "$(px "$W" 0.53)" "$(px "$H" 0.80)")
    th=$(place '^Pictures - Thunar' "$(px "$W" 0.50)" "$(px "$H" 0.36)" "$(px "$W" 0.44)" "$(px "$H" 0.50)")
    order="$mp $ff $th"
  fi
  # Raised back to front: the last one has the keyboard.
  for id in $order; do xdotool windowactivate --sync "$id" 2>/dev/null || true; done
}
arrange
sleep 3
arrange
echo "picture-desktop: ready"
wait
