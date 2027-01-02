import QtQuick
import Quickshell.Services.Mpris
import qs.Commons
import qs.Ui
import "Model.js" as Model

// Play/pause and the current title for khz-player, and the host for its panel.
// Only the player whose MPRIS identity is khz-player is ever shown or driven;
// with none running the widget takes no space.
BarWidget {
  id: root
  moduleName: "brillliand.khz-player"

  // The only place the plugin reads the MPRIS player list.
  readonly property var player: Model.pickPlayer(Mpris.players)

  visible: player !== null
  implicitWidth: !visible ? 0 : vertical ? barSize : buttons.implicitWidth
  implicitHeight: !vertical ? barSize : visible ? buttons.implicitHeight : 0

  // Never empty: WidgetButton hides itself without text, and the panel opens
  // from that button.
  readonly property string title: Model.barLabel(player ? player.trackTitle : "", 40) || strings.t("bar.noTitle")

  // ---- Panel. Shape contract for shell.summon/hide/toggle routing:
  //      Bar.findPanelWidget requires open/close/opened on the bar-widget root.
  readonly property bool opened: panelLoader.item ? panelLoader.item.opened === true : false

  function open() {
    if (panelLoader.item) panelLoader.item.open()
  }

  function close() {
    if (panelLoader.item) panelLoader.item.close()
  }

  function togglePanel() {
    if (panelLoader.item) panelLoader.item.toggle()
  }

  // Forwarded so this widget can stand in for the panel as the bar's popout
  // identity: Bar.requestPopout prefers closeForPopoutSwitch over close, and
  // KeyboardPanel reads popoutSwitchClosing back off its owner.
  readonly property bool popoutSwitchClosing: panelLoader.item ? panelLoader.item.popoutSwitchClosing === true : false

  function closeForPopoutSwitch() {
    if (panelLoader.item) panelLoader.item.closeForPopoutSwitch()
  }

  function injectPanel() {
    var target = panelLoader.item
    if (!target) return
    if ("bar" in target) target.bar = root.bar
    if ("settings" in target) target.settings = root.settings
    if ("anchorItem" in target) target.anchorItem = titleButton
    if ("hostWidget" in target) target.hostWidget = root
  }

  onBarChanged: injectPanel()
  onSettingsChanged: injectPanel()

  Loader {
    id: panelLoader
    active: true
    source: Qt.resolvedUrl("Panel.qml")
    visible: false
    onLoaded: {
      root.injectPanel()
      Qt.callLater(root.injectPanel)
    }
  }

  ShellIpc {
    target: "brillliand.khz-player"

    function open(): void { root.open() }
    function close(): void { root.close() }
    function show(): void { root.open() }
    function hide(): void { root.close() }
    function toggle(): void { root.togglePanel() }
  }

  // A row on a horizontal bar, a column on a vertical one, where a note stands
  // for the title.
  Grid {
    id: buttons
    columns: root.vertical ? 1 : 2

    WidgetButton {
      id: playButton
      bar: root.bar
      text: root.player && root.player.isPlaying ? "\u{F03E4}" : "\u{F040A}"
      tooltipText: strings.t("tooltip.playPause")
      onPressed: function() {
        if (root.player && root.player.canTogglePlaying) root.player.togglePlaying()
      }
    }

    WidgetButton {
      id: titleButton
      bar: root.bar
      text: root.vertical ? "\u{F075A}" : root.title
      tooltipText: root.vertical ? root.title : root.player && root.player.trackArtist ? root.player.trackArtist : ""
      onPressed: function() { root.togglePanel() }
    }
  }

  Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }
}