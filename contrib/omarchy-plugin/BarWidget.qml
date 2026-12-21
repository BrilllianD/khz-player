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
  implicitWidth: visible ? row.implicitWidth : 0
  implicitHeight: barSize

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

  Row {
    id: row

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
      text: root.player ? Model.barLabel(root.player.trackTitle, 40) : ""
      tooltipText: root.player && root.player.trackArtist ? root.player.trackArtist : ""
      onPressed: function() { root.togglePanel() }
    }
  }

  Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }
}