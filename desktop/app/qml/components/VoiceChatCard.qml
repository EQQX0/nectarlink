// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import app.nectarlink

// An app's voice chat on the phone (a game party, a chat app), to move to this
// PC's speakers and microphone (call.audio.app).
Card {
    id: card

    readonly property var chats: { try { return JSON.parse(PhoneCall.voiceChats) } catch (e) { return [] } }
    readonly property bool here: PhoneCall.voiceChat.length > 0
    readonly property string status: PhoneCall.voiceChatStatus

    Column {
        width: parent.width
        spacing: 10

        Txt { text: qsTr("Voice chats"); role: "label"; muted: true }

        Txt {
            width: parent.width
            wrapMode: Text.WordWrap
            role: "bodySmall"
            muted: true
            text: card.here ? (PhoneCall.voiceChatStarting
                    ? qsTr("Moving %1 to this PC…").arg(PhoneCall.voiceChat)
                    : qsTr("%1 sounds on this PC.").arg(PhoneCall.voiceChat))
                : card.status === "loading" ? qsTr("Asking the phone…")
                : card.status === "failed" ? qsTr("The phone didn't answer.")
                : card.status === "ready" && card.chats.length === 0 ? qsTr("No app is in a voice chat on the phone.")
                : card.status === "ready" ? qsTr("Pick one to hear and talk on this PC.")
                : qsTr("Hear and talk in a game party or app chat from this PC.")
        }

        Repeater {
            model: !card.here && card.status === "ready" ? card.chats : []
            delegate: Item {
                id: chat
                required property var modelData
                width: parent.width
                height: move.height
                Txt {
                    anchors.left: parent.left
                    anchors.right: move.left
                    anchors.rightMargin: 12
                    anchors.verticalCenter: parent.verticalCenter
                    text: chat.modelData.name
                    elide: Text.ElideRight
                }
                Button {
                    id: move
                    anchors.right: parent.right
                    size: "sm"
                    variant: "tonal"
                    text: qsTr("On PC")
                    onClicked: PhoneCall.moveVoiceChat(chat.modelData.package)
                }
            }
        }

        // One app's sound, shared into the chat while it's here.
        Column {
            id: sharing
            width: parent.width
            spacing: 10
            visible: card.here && !PhoneCall.voiceChatStarting && PhoneCall.canShare

            readonly property var apps: { try { return JSON.parse(PhoneCall.shareApps) } catch (e) { return [] } }
            readonly property bool on: PhoneCall.shareName.length > 0
            // Whether the list was asked for, to say when nothing plays.
            property bool looked: false

            Txt {
                width: parent.width
                wrapMode: Text.WordWrap
                role: "bodySmall"
                muted: true
                text: sharing.on ? qsTr("Sharing %1. Your friends hear it with your voice.").arg(PhoneCall.shareName)
                    : sharing.looked && sharing.apps.length === 0 ? qsTr("No app is playing sound. Play something first.")
                    : qsTr("Play an app's sound to your friends.")
            }

            ValueSlider {
                width: parent.width
                visible: sharing.on
                label: qsTr("Shared sound volume")
                value: PhoneCall.shareVolume
                valueText: qsTr("%1%").arg(value)
                onMoved: (v) => PhoneCall.changeShareVolume(v)
            }

            Repeater {
                model: sharing.on ? [] : sharing.apps
                delegate: Item {
                    id: app
                    required property var modelData
                    width: parent.width
                    height: share.height
                    Txt {
                        anchors.left: parent.left
                        anchors.right: share.left
                        anchors.rightMargin: 12
                        anchors.verticalCenter: parent.verticalCenter
                        text: app.modelData.name
                        elide: Text.ElideRight
                    }
                    Button {
                        id: share
                        anchors.right: parent.right
                        size: "sm"
                        variant: "tonal"
                        text: qsTr("Share")
                        onClicked: PhoneCall.shareApp(app.modelData.id)
                    }
                }
            }

            Button {
                size: "sm"
                variant: "tonal"
                text: sharing.on ? qsTr("Stop sharing") : qsTr("Share an app's sound")
                onClicked: {
                    sharing.looked = !sharing.on
                    if (sharing.on)
                        PhoneCall.stopSharing()
                    else
                        PhoneCall.findShareApps()
                }
            }
        }

        Button {
            size: "sm"
            variant: "tonal"
            busy: card.status === "loading"
            text: card.here ? qsTr("Back to phone")
                : card.status === "idle" ? qsTr("Find voice chats") : qsTr("Check again")
            onClicked: card.here ? PhoneCall.stopVoiceChat() : PhoneCall.findVoiceChats()
        }
    }
}
