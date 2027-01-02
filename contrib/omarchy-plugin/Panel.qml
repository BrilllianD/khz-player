import QtQuick
import qs.Commons
import qs.Commons as Commons
import qs.Ui
import "Model.js" as Model

// The khz-player panel: art, title, artist, time, seek, transport with shuffle
// and repeat, volume and the playback rate, driven by the same keys as the
// player itself.
Panel {
  id: root
  moduleName: "brillliand.khz-player"
  ipcTarget: "brillliand.khz-player"
  manageIpc: false

  property var anchorItem: null

  // The bar tracks the widget mounted in its slot, not this nested panel;
  // everything the bar identifies a panel by has to be that widget.
  property var hostWidget: null
  readonly property var barIdentity: hostWidget || root

  readonly property var player: hostWidget ? hostWidget.player : null

  function open() {
    root.controller.show()
  }

  function close() {
    root.controller.hide()
  }

  function toggle() {
    if (root.opened) root.close()
    else root.open()
  }

  // Apply one {action, value} from the key table or a clicked button. Every
  // action except close needs a player.
  function apply(a) {
    if (!a) return
    if (a.action === "close") { root.close(); return }
    var p = root.player
    if (!p) return
    if (a.action === "previous") { if (p.canGoPrevious) p.previous() }
    else if (a.action === "next") { if (p.canGoNext) p.next() }
    else if (a.action === "play" || a.action === "pauseToggle") {
      var call = Model.transportCall(a.action, p)
      if (call === "restart") p.position = 0
      else if (call === "play") p.play()
      else if (call === "pause") p.pause()
    }
    else if (a.action === "shuffle") { if (p.shuffleSupported) p.shuffle = !p.shuffle }
    else if (a.action === "repeat") { if (p.loopSupported) p.loopState = Model.nextLoopState(p.loopState) }
    else if (a.action === "rateReset") { p.rate = 1 }
    else if (a.action === "stop") { p.stop() }
    else if (a.action === "togglePlaying") { p.togglePlaying() }
    else if (a.action === "seek") { if (p.canSeek) p.seek(a.value) }
    else if (a.action === "volume") {
      if (!p.volumeSupported) return
      var v = Model.volumeStep(p.volume, a.value)
      if (v !== null) p.volume = v
    } else if (a.action === "rate") {
      var r = Model.rateStep(p.rate, a.value, p.minRate, p.maxRate)
      if (r !== null) p.rate = r
    }
  }

  // MPRIS Position does not refresh itself, so the time label asks its player
  // while a track plays.
  Timer {
    interval: 500
    repeat: true
    running: root.opened && root.player !== null && root.player.isPlaying
    onTriggered: root.player.positionChanged()
  }

  Translations {
    id: strings
    directory: Qt.resolvedUrl("i18n")
  }

  KeyboardPanel {
    id: panel
    anchorItem: root.anchorItem
    owner: root.barIdentity
    bar: root.bar
    open: root.opened
    // Anchor under the title button rather than the middle of the bar.
    centerOnBar: false
    focusTarget: panel.loadedContent
    contentWidth: panel.fittedContentWidth(Style.space(320))
    contentHeight: panel.fittedContentHeight(panel.loadedContentHeight)

    content: Item {
      id: contentItem
      focus: true
      Keys.priority: Keys.BeforeItem
      Keys.onPressed: function(event) {
        var a = Model.keyAction(event.key, event.modifiers, event.nativeScanCode)
        if (a) {
          if (!event.isAutoRepeat || !Model.oncePerPress(a.action)) root.apply(a)
          event.accepted = true
        }
      }
      implicitHeight: contentColumn.implicitHeight

      Column {
        id: contentColumn
        width: parent.width
        spacing: Style.space(8)

        Image {
          id: art
          readonly property string artUrl: root.player ? Model.artSource(root.player.trackArtUrl) : ""
          visible: root.player !== null && artUrl !== ""
          asynchronous: true
          anchors.horizontalCenter: parent.horizontalCenter
          width: Style.space(96)
          height: Style.space(96)
          fillMode: Image.PreserveAspectFit
          source: artUrl
        }

        Text {
          textFormat: Text.PlainText
          visible: root.player !== null
          width: parent.width
          horizontalAlignment: Text.AlignHCenter
          elide: Text.ElideRight
          text: root.player ? (root.player.trackTitle || "") : ""
          color: bar ? bar.foreground : Commons.Color.foreground
          font.family: bar ? bar.fontFamily : Style.font.family
          font.pixelSize: Style.font.subtitle
          font.bold: true
        }

        Text {
          textFormat: Text.PlainText
          visible: root.player !== null
          width: parent.width
          horizontalAlignment: Text.AlignHCenter
          elide: Text.ElideRight
          text: root.player ? (root.player.trackArtist || "") : ""
          color: Qt.darker(bar ? bar.foreground : Commons.Color.foreground, 1.5)
          font.family: bar ? bar.fontFamily : Style.font.family
          font.pixelSize: Style.font.body
        }

        Text {
          textFormat: Text.PlainText
          visible: root.player !== null
          width: parent.width
          horizontalAlignment: Text.AlignHCenter
          text: root.player
            ? Model.formatTime(root.player.position) + " / " + Model.formatTime(root.player.length)
            : ""
          color: bar ? bar.foreground : Commons.Color.foreground
          font.family: bar ? bar.fontFamily : Style.font.family
          font.pixelSize: Style.font.body
        }

        PanelSlider {
          id: seekSlider
          width: parent.width
          visible: root.player !== null
          minimum: 0
          maximum: root.player && isFinite(root.player.length) ? root.player.length : 0
          value: root.player ? root.player.position : 0
          enabled: !!root.player && root.player.canSeek && root.player.lengthSupported && root.player.length > 0
          // Only the release writes Position: a moved handler would send a
          // SetPosition call for every pixel of the drag.
          onReleased: function(v) {
            if (root.player) root.player.position = Model.clampPosition(v, root.player.length)
          }
        }

        Row {
          anchors.horizontalCenter: parent.horizontalCenter
          visible: root.player !== null
          spacing: Style.space(6)
          // The row keeps shuffle, previous, play, next, repeat in every
          // language, matching their glyphs; media controls are not mirrored.
          LayoutMirroring.enabled: false
          LayoutMirroring.childrenInherit: true

          Button {
            iconText: root.player && root.player.shuffle ? "\u{F049D}" : "\u{F049E}"
            tooltipText: strings.t("tooltip.shuffle")
            selected: !!root.player && root.player.shuffle
            foreground: bar ? bar.foreground : Commons.Color.foreground
            horizontalPadding: Style.spacing.controlPaddingX
            verticalPadding: Style.spacing.controlPaddingY
            enabled: !!root.player && root.player.shuffleSupported
            opacity: enabled ? 1.0 : 0.4
            onClicked: root.apply({ action: "shuffle" })
          }

          Button {
            iconText: "\u{F04AE}"
            tooltipText: strings.t("tooltip.previous")
            foreground: bar ? bar.foreground : Commons.Color.foreground
            horizontalPadding: Style.spacing.controlPaddingX
            verticalPadding: Style.spacing.controlPaddingY
            enabled: !!root.player && root.player.canGoPrevious
            opacity: enabled ? 1.0 : 0.4
            onClicked: root.apply({ action: "previous" })
          }

          Button {
            iconText: root.player && root.player.isPlaying ? "\u{F03E4}" : "\u{F040A}"
            tooltipText: strings.t("tooltip.playPause")
            foreground: bar ? bar.foreground : Commons.Color.foreground
            horizontalPadding: Style.spacing.panelGap
            verticalPadding: Style.spacing.controlPaddingY
            iconSize: Style.font.iconLarge
            enabled: !!root.player && (root.player.canTogglePlaying || root.player.canPlay || root.player.canPause)
            opacity: enabled ? 1.0 : 0.4
            onClicked: root.apply({ action: "togglePlaying" })
          }

          Button {
            iconText: "\u{F04AD}"
            tooltipText: strings.t("tooltip.next")
            foreground: bar ? bar.foreground : Commons.Color.foreground
            horizontalPadding: Style.spacing.controlPaddingX
            verticalPadding: Style.spacing.controlPaddingY
            enabled: !!root.player && root.player.canGoNext
            opacity: enabled ? 1.0 : 0.4
            onClicked: root.apply({ action: "next" })
          }

          Button {
            iconText: !root.player || root.player.loopState === Model.LoopState.None ? "\u{F0457}"
              : root.player.loopState === Model.LoopState.Track ? "\u{F0458}" : "\u{F0456}"
            tooltipText: !root.player || root.player.loopState === Model.LoopState.None ? strings.t("tooltip.repeatOff")
              : root.player.loopState === Model.LoopState.Track ? strings.t("tooltip.repeatOne") : strings.t("tooltip.repeatAll")
            selected: !!root.player && root.player.loopState !== Model.LoopState.None
            foreground: bar ? bar.foreground : Commons.Color.foreground
            horizontalPadding: Style.spacing.controlPaddingX
            verticalPadding: Style.spacing.controlPaddingY
            enabled: !!root.player && root.player.loopSupported
            opacity: enabled ? 1.0 : 0.4
            onClicked: root.apply({ action: "repeat" })
          }
        }

        Text {
          textFormat: Text.PlainText
          visible: !!root.player && root.player.volumeSupported
          text: strings.t("panel.volume")
          color: Qt.darker(bar ? bar.foreground : Commons.Color.foreground, 1.5)
          font.family: bar ? bar.fontFamily : Style.font.family
          font.pixelSize: Style.font.caption
        }

        PanelSlider {
          width: parent.width
          visible: !!root.player && root.player.volumeSupported
          minimum: 0
          maximum: 1
          step: 0.02
          value: root.player ? root.player.volume : 0
          onMoved: function(v) {
            if (root.player) root.player.volume = v
          }
        }

        // Only shown once khz-player publishes a Rate other than 1.
        Text {
          textFormat: Text.PlainText
          visible: !!root.player && Math.abs(root.player.rate - 1) > 0.001
          text: root.player ? strings.t("panel.speed").arg(Commons.I18n.formatNumber(root.player.rate, 2)) : ""
          color: bar ? bar.foreground : Commons.Color.foreground
          font.family: bar ? bar.fontFamily : Style.font.family
          font.pixelSize: Style.font.body
        }

        Text {
          textFormat: Text.PlainText
          visible: !root.player
          width: parent.width
          horizontalAlignment: Text.AlignHCenter
          text: strings.t("panel.notRunning")
          color: bar ? bar.foreground : Commons.Color.foreground
          font.family: bar ? bar.fontFamily : Style.font.family
          font.pixelSize: Style.font.body
        }
      }
    }
  }
}