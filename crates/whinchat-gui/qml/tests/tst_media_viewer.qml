import QtQuick
import QtQuick.Controls.Basic
import QtTest
import eu.whinchat.app
import "../"

// The picture viewer and the file gallery (mock App, Messaging and Media): zoom, pan, next and
// previous, the reasons a picture fails, and the gallery's filters and buttons.
Item {
    width: 800; height: 640

    MediaViewer { id: viewer; accountId: "corp:alpha"; convId: "c2" }
    MediaGallery { id: gallery; accountId: "corp:alpha"; convId: "c2" }
    SignalSpy { id: saved; target: viewer; signalName: "saveRequested" }
    SignalSpy { id: opened; target: gallery; signalName: "imageRequested" }
    SignalSpy { id: jumped; target: gallery; signalName: "jumpRequested" }
    SignalSpy { id: galleryMessageSaved; target: gallery; signalName: "saveRequested" }

    TestCase {
        name: "MediaViewer"; when: windowShown

        function find(item, name) {
            for (const c of item.children) {
                if (c.objectName === name) return c
                const r = find(c, name)
                if (r) return r
            }
            return null
        }
        function collect(item, pred, out) {
            out = out || []
            for (const c of item.children) {
                if (pred(c)) out.push(c)
                collect(c, pred, out)
            }
            return out
        }
        function init() {
            App.language = "en"; App.init()
            Media.calls = []; Media.pictures = ({}); Media.voices = ({}); Media.pictureSizes = ({}); Media.failures = ({})
            App.mutateMessages("corp:alpha", "c2", list => {
                if (!list.some(m => m.id === "files2"))
                    list.push({ id: "files2", sender: "Demo Delta", text: "", sentAtMs: Date.now(), fromMe: false, pending: false, failed: false, externalUnlocked: false,
                                attachmentsJson: JSON.stringify([
                                    { id: "a3", name: "second.jpg", size: 2048, mime: "image/jpeg", kind: "image", thumb: true },
                                    { id: "a4", name: "voice-message.ogg", size: 4000, mime: "audio/ogg", kind: "audio", thumb: false }]) })
                return list
            })
            saved.clear(); opened.clear(); jumped.clear(); galleryMessageSaved.clear()
            wait(20)
        }
        function cleanup() { viewer.close(); gallery.close() }
        function pictures() { return JSON.parse(Media.filesJson("corp:alpha", "c2")).filter(f => f.kind === "image").reverse() }
        function show(at) {
            viewer.show(pictures(), at || 0)
            tryVerify(() => viewer.opened)
            tryVerify(() => viewer.ready)
        }
        function view() { return find(viewer.contentItem, "viewerView") }
        function pic() { return find(viewer.contentItem, "viewerPicture") }
        function zoomText() { return find(viewer.contentItem, "viewerZoomText").text }

        // ---- the viewer
        function test_a_picture_is_asked_for_only_when_the_viewer_opens() {
            compare(Media.calls.length, 0)
            show(0)
            compare(Media.calls.filter(c => c.indexOf("view ") === 0).length, 1)
            verify(pic().visible)
            compare(find(viewer.contentItem, "viewerStatus").visible, false)
        }
        function test_a_small_picture_is_shown_at_100_percent_and_never_enlarged() {
            show(0)
            verify(viewer.fit)
            compare(zoomText(), "100 %")
            compare(pic().width, 400)
        }
        function test_a_large_picture_is_fitted_into_the_window() {
            Media.pictureSizes = ({ "corp:alpha|c2|files1|a1": { w: 4000, h: 3000 } })
            show(0)
            verify(viewer.fit)
            verify(viewer.factor < 0.3)
            verify(pic().width <= view().width + 1)
            verify(pic().height <= view().height + 1)
            verify(!viewer.overflows)
        }
        function test_the_keys_zoom_and_fit() {
            show(0)
            keyClick(Qt.Key_Plus)
            verify(!viewer.fit)
            fuzzyCompare(viewer.factor, 1.25, 0.001)
            compare(zoomText(), "125 %")
            keyClick(Qt.Key_Minus)
            keyClick(Qt.Key_Minus)
            fuzzyCompare(viewer.factor, 0.8, 0.001)
            keyClick(Qt.Key_1)
            compare(viewer.factor, 1)
            keyClick(Qt.Key_0)
            verify(viewer.fit)
        }
        function test_zoom_is_limited() {
            show(0)
            for (let i = 0; i < 30; i++) keyClick(Qt.Key_Plus)
            compare(viewer.factor, viewer.zoomMax)
            verify(!find(viewer.contentItem, "viewerZoomIn").enabled)
            for (let i = 0; i < 60; i++) keyClick(Qt.Key_Minus)
            compare(viewer.factor, viewer.zoomMin)
            verify(!find(viewer.contentItem, "viewerZoomOut").enabled)
        }
        function test_the_wheel_zooms_around_the_pointer() {
            show(0)
            const v = view()
            mouseWheel(v, v.width / 2, v.height / 2, 0, 120)
            verify(viewer.factor > 1)
            const up = viewer.factor
            mouseWheel(v, v.width / 2, v.height / 2, 0, -120)
            verify(viewer.factor < up)
        }
        function test_the_buttons_zoom_and_restore() {
            show(0)
            mouseClick(find(viewer.contentItem, "viewerZoomIn"))
            fuzzyCompare(viewer.factor, 1.25, 0.001)
            mouseClick(find(viewer.contentItem, "viewerFit"))
            verify(viewer.fit)
            mouseClick(find(viewer.contentItem, "viewerZoomOut"))
            fuzzyCompare(viewer.factor, 0.8, 0.001)
            mouseClick(find(viewer.contentItem, "viewerActual"))
            compare(viewer.factor, 1)
        }
        function test_arrows_pan_a_zoomed_picture_and_change_the_picture_when_it_fits() {
            Media.pictureSizes = ({ "corp:alpha|c2|files1|a1": { w: 2000, h: 1500 } })
            show(0)
            keyClick(Qt.Key_1)
            verify(viewer.overflows)
            const v = view()
            const x = v.contentX
            keyClick(Qt.Key_Right)
            verify(v.contentX > x)
            keyClick(Qt.Key_Left)
            compare(v.contentX, x)
            compare(viewer.index, 0, "panning does not change the picture")
            keyClick(Qt.Key_0)
            keyClick(Qt.Key_Right)
            tryCompare(viewer, "index", 1)
        }
        function test_next_and_previous_walk_through_the_pictures_of_the_conversation() {
            show(0)
            verify(!find(viewer.contentItem, "viewerPrev").enabled)
            mouseClick(find(viewer.contentItem, "viewerNext"))
            compare(viewer.index, 1)
            tryVerify(() => viewer.ready)
            compare(Media.calls.filter(c => c.indexOf("view ") === 0).length, 2)
            verify(!find(viewer.contentItem, "viewerNext").enabled)
            keyClick(Qt.Key_PageUp)
            compare(viewer.index, 0)
            keyClick(Qt.Key_End)
            compare(viewer.index, 1)
            keyClick(Qt.Key_Home)
            compare(viewer.index, 0)
        }
        function test_escape_closes_the_viewer() {
            show(0)
            keyClick(Qt.Key_Escape)
            tryVerify(() => !viewer.visible)
        }
        function test_a_picture_that_cannot_be_made_shows_the_reason() {
            Media.failures = ({ "corp:alpha|c2|files1|a1": "the picture is too large" })
            viewer.show(pictures(), 0)
            tryVerify(() => viewer.info.state === "failed")
            const status = find(viewer.contentItem, "viewerStatus")
            verify(status.visible)
            verify(status.text.indexOf("the picture is too large") >= 0)
            verify(!pic().visible)
            verify(!find(viewer.contentItem, "viewerZoomIn").enabled)
        }
        function test_save_hands_the_picture_to_the_window() {
            show(1)
            mouseClick(find(viewer.contentItem, "viewerSave"))
            compare(saved.count, 1)
            compare(saved.signalArguments[0][0].attachmentId, "a3")
        }
        function test_the_viewer_has_names_for_assistive_technology() {
            show(0)
            verify(view().Accessible.name.indexOf("harbour-sketch.png") >= 0)
            verify(pic().Accessible.name === "harbour-sketch.png")
            for (const n of ["viewerPrev", "viewerNext", "viewerZoomIn", "viewerZoomOut", "viewerClose"])
                verify(find(viewer.contentItem, n).Accessible.name !== "", n)
            for (const n of ["viewerFit", "viewerActual", "viewerSave"])
                verify(find(viewer.contentItem, n).text !== "", n)
        }

        // ---- the gallery
        function openGallery() {
            gallery.show()
            tryVerify(() => gallery.opened)
            wait(120)   // the dialog finds its size and position
        }
        function rows() { return collect(gallery.contentItem, it => it.objectName === "galleryOpen" || it.objectName === "gallerySave") }
        function saveButtons() { return collect(gallery.contentItem, it => it.objectName === "gallerySave") }
        function pick(label) {
            wait(120)   // the dialog finds its size and position again
            mouseClick(filterButton(label))
        }
        function filterButton(label) {
            return collect(gallery.contentItem, it => it instanceof ChoiceButton && it.label.indexOf(label) === 0)[0]
        }
        function test_the_gallery_lists_the_files_newest_first() {
            openGallery()
            const saves = saveButtons()
            compare(saves.length, 4)
            compare(gallery.files.map(f => f.name), ["second.jpg", "voice-message.ogg", "harbour-sketch.png", "build-logs.zip"])
        }
        function test_the_filters_narrow_the_list() {
            openGallery()
            pick("Pictures")
            compare(gallery.files.length, 2)
            tryCompare(saveButtons(), "length", 2)
            pick("Audio")
            compare(gallery.files.length, 1)
            pick("Other")
            compare(gallery.files.length, 1)
            compare(gallery.files[0].name, "build-logs.zip")
            pick("All")
            compare(gallery.files.length, 4)
        }
        function test_the_filter_buttons_show_the_counts() {
            openGallery()
            verify(filterButton("All").label.indexOf("4") >= 0)
            verify(filterButton("Pictures").label.indexOf("2") >= 0)
        }
        function test_a_conversation_without_files_says_so() {
            gallery.convId = "c3"
            openGallery()
            verify(find(gallery.contentItem, "galleryEmpty").visible)
            gallery.convId = "c2"
        }
        function test_a_picture_opens_in_the_viewer_and_a_file_can_be_saved() {
            openGallery()
            mouseClick(collect(gallery.contentItem, it => it.objectName === "galleryOpen" && it.visible)[0])
            compare(opened.count, 1)
            compare(opened.signalArguments[0][1], "a3")
            mouseClick(saveButtons()[2])
            compare(galleryMessageSaved.count, 1)
            compare(galleryMessageSaved.signalArguments[0][1], "a1")
        }
        function test_show_in_conversation_closes_the_gallery_and_names_the_message() {
            openGallery()
            mouseClick(collect(gallery.contentItem, it => it.objectName === "galleryJump")[0])
            compare(jumped.count, 1)
            compare(jumped.signalArguments[0][0], "files2")
            tryVerify(() => !gallery.visible)
        }
        function test_a_voice_message_shows_its_length_once_it_was_loaded() {
            Media.loadVoice("corp:alpha", "c2", "files2", "a4")
            openGallery()
            verify(gallery.files[1].voice)
            const row = collect(gallery.contentItem, it => it.Accessible.role === Accessible.ListItem)[1]
            verify(row.Accessible.name.indexOf("0:03") >= 0, row.Accessible.name)
        }
    }
}
