import QtQuick
import QtQuick.Controls

// A menu as wide as its widest visible entry, so long German and French entries are not cut,
// and never wider than the window.
Menu {
    width: {
        let w = implicitWidth
        for (let i = 0; i < count; i++) {
            const it = itemAt(i)
            if (it && it.visible)
                w = Math.max(w, it.implicitWidth + leftPadding + rightPadding)
        }
        return Overlay.overlay ? Math.min(w, Overlay.overlay.width - 2 * Theme.s2) : w
    }
}
