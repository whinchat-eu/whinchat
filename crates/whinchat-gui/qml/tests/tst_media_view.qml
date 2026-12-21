import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The media parts inside the message view (mock App, Messaging and Media): a click on a picture
// opens the viewer, voice messages get the voice card, the header button opens the gallery,
// "show in the conversation" scrolls to the message, and the panic lock closes it all.
Item {
    width: 800; height: 720

    MessageView { id: mv; anchors.fill: parent }

    TestCase {
        name: "MediaInView"; when: windowShown

        function all(item, pred, out) {
            out = out || []
            for (const c of item.children) {
                if (pred(c)) out.push(c)
                all(c, pred, out)
            }
            return out
        }
        function named(name) { return all(mv, it => it.objectName === name && it.visible) }
        function init() {
            App.language = "en"; App.init()
            Media.calls = []; Media.pictures = ({}); Media.voices = ({}); Media.failures = ({}); Media.stop(); Media.recordCancel()
            Media.calls = []
            Messaging.capsOverride = ({})
            Messaging.calls = []
            App.selectConversation("corp:alpha", "c2")
            wait(300)
        }
        function cleanup() { mv.closeMedia() }
        function addVoice() {
            App.mutateMessages("corp:alpha", "c2", list => {
                list.push({ id: "voice1", sender: "Demo Delta", text: "", sentAtMs: Date.now(), fromMe: false, pending: false, failed: false, externalUnlocked: false,
                            attachmentsJson: JSON.stringify([{ id: "vm1", name: "voice-message.ogg", size: 4000, mime: "audio/ogg", kind: "audio", thumb: false }]) })
                return list
            })
            wait(300)
        }

        function test_a_click_on_a_picture_preview_opens_the_viewer() {
            const areas = named("previewArea")
            compare(areas.length, 1)
            compare(Media.calls.length, 0, "nothing is fetched by showing the message")
            mouseClick(areas[0])
            tryVerify(() => mv.pictureViewer.opened)
            tryVerify(() => mv.pictureViewer.ready)
            compare(Media.calls.filter(c => c.indexOf("view a1") === 0).length, 1)
            compare(mv.pictureViewer.items.length, 1)
        }
        function test_the_view_button_of_the_card_opens_the_viewer() {
            const b = named("viewButton")
            compare(b.length, 1, "only the picture has one")
            b[0].clicked()
            tryVerify(() => mv.pictureViewer.opened)
            compare(mv.pictureViewer.current.attachmentId, "a1")
        }
        function test_a_voice_message_gets_the_voice_card_and_a_file_keeps_the_file_card() {
            addVoice()
            compare(all(mv, it => it instanceof VoiceCard).length, 1)
            compare(all(mv, it => it instanceof AttachmentCard).length, 2)
        }
        function test_the_header_button_opens_the_gallery() {
            mouseClick(named("galleryButton")[0])
            tryVerify(() => mv.fileGallery.opened)
            compare(mv.fileGallery.all.length, 2)
        }
        function test_show_in_the_conversation_marks_the_message() {
            mv.openGallery()
            tryVerify(() => mv.fileGallery.opened)
            wait(120)
            const jumps = all(mv.fileGallery.contentItem, it => it.objectName === "galleryJump")
            compare(jumps.length, 2)
            mouseClick(jumps[1])
            tryVerify(() => mv.highlightId === "files1")
            tryVerify(() => !mv.fileGallery.visible)
        }
        function test_the_panic_lock_closes_the_viewer_the_gallery_and_the_consent_text() {
            Messaging.capsOverride = ({ "corp:alpha": { voiceMessages: true } })
            mv.viewPicture("files1", "a1")
            tryVerify(() => mv.pictureViewer.opened)
            mv.openGallery()
            mv.composerItem.recorderItem.dialog.open()
            tryVerify(() => mv.composerItem.recorderItem.dialog.opened)
            mv.closeMedia()
            tryVerify(() => !mv.pictureViewer.visible && !mv.fileGallery.visible && !mv.composerItem.recorderItem.dialog.visible)
        }
        function test_the_record_button_follows_the_backend() {
            const b = all(mv, it => it.objectName === "recordButton")[0]
            verify(!b.visible, "Teams has no voice messages")
            Messaging.capsOverride = ({ "corp:alpha": { voiceMessages: true } })
            mv.composerItem.caps = Messaging.capsObject["corp:alpha"]
            verify(b.visible)
        }
    }
}
