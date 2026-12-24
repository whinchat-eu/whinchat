import QtQuick

// A QR code drawn from its rows ("0"/"1" strings, without the quiet zone), black on white.
Canvas {
    property var rows: []
    readonly property int quiet: 4
    visible: rows.length > 0
    Accessible.role: Accessible.Graphic
    onRowsChanged: requestPaint()
    onPaint: {
        const ctx = getContext("2d")
        ctx.reset()
        ctx.fillStyle = "#ffffff"
        ctx.fillRect(0, 0, width, height)
        const n = rows.length
        if (n === 0)
            return
        const cell = Math.floor(Math.min(width, height) / (n + 2 * quiet))
        const off = Math.floor((Math.min(width, height) - cell * n) / 2)
        ctx.fillStyle = "#000000"
        for (let y = 0; y < n; y++)
            for (let x = 0; x < n; x++)
                if (rows[y].charAt(x) === "1")
                    ctx.fillRect(off + x * cell, off + y * cell, cell, cell)
    }
}
