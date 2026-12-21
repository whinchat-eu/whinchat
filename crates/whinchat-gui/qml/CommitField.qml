import QtQuick
import eu.whinchat.app

// A text field that shows `value` and reports a changed text once, when the
// person presses Enter or leaves the field (`committed`). Empty text is not
// reported; the field goes back to `value`.
InputField {
    id: root
    property string value
    signal committed(string text)

    function commit() {
        const t = text.trim()
        if (t !== "" && t !== value)
            committed(t)
        else
            text = value
    }

    Binding on text {
        value: root.value
        when: !root.activeFocus
    }
    onEditingFinished: commit()
}
