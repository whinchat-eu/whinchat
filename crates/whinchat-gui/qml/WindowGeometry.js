.pragma library

// Where a detached chat window may be placed (docs/windows.md). Plain functions, tested in
// tests/tst_windows.qml. A rectangle is {x, y, w, h}; a screen is {x, y, width, height}.

// How much of a remembered window has to lie on a screen for the window to stay where it was.
var MIN_VISIBLE_W = 120
var MIN_VISIBLE_H = 60

function overlap(g, s) {
    const w = Math.min(g.x + g.w, s.x + s.width) - Math.max(g.x, s.x)
    const h = Math.min(g.y + g.h, s.y + s.height) - Math.max(g.y, s.y)
    return { w: Math.max(0, w), h: Math.max(0, h) }
}

function isRect(g) {
    return g !== null && g !== undefined && isFinite(g.x) && isFinite(g.y) && isFinite(g.w) && isFinite(g.h)
        && g.w > 0 && g.h > 0
}

// The remembered rectangle brought onto a screen that exists now: the one it overlaps most;
// when too little of it is visible (the monitor is gone) the first screen, centred. The size
// is kept within the screen and above the minimum. `null` when there is nothing to restore
// (no rectangle, or no screens known): the window manager places the window then.
function clamp(g, screens, minW, minH) {
    if (!isRect(g) || !screens || screens.length === 0)
        return null
    let best = screens[0]
    let bestArea = -1
    let seen = false
    for (let i = 0; i < screens.length; i++) {
        const o = overlap(g, screens[i])
        if (o.w * o.h > bestArea) {
            best = screens[i]
            bestArea = o.w * o.h
            seen = o.w >= Math.min(MIN_VISIBLE_W, g.w) && o.h >= Math.min(MIN_VISIBLE_H, g.h)
        }
    }
    const w = Math.round(Math.min(Math.max(g.w, minW), Math.max(minW, best.width)))
    const h = Math.round(Math.min(Math.max(g.h, minH), Math.max(minH, best.height)))
    if (!seen) {
        return { x: Math.round(best.x + (best.width - w) / 2), y: Math.round(best.y + (best.height - h) / 2), w: w, h: h }
    }
    return {
        x: Math.round(Math.min(Math.max(g.x, best.x), Math.max(best.x, best.x + best.width - w))),
        y: Math.round(Math.min(Math.max(g.y, best.y), Math.max(best.y, best.y + best.height - h))),
        w: w,
        h: h
    }
}

// The windows of the app in the order Ctrl+Tab goes through them; `at` is the current one
// (-1 when none), `delta` is 1 or -1.
function nextIndex(count, at, delta) {
    if (count <= 0)
        return -1
    return ((at < 0 ? (delta > 0 ? -1 : 0) : at) + delta + count) % count
}
