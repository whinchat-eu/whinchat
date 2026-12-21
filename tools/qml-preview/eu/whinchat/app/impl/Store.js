.pragma library

// Shared data of the mock: plain arrays per model name and the ListModel objects
// that show them. The model singletons attach themselves when QML first touches
// them; App.qml writes the arrays and calls publish().
var data = { accounts: [], areas: [], conversations: [], messages: [], messages2: [], traffic: [], datasheet: [] }
var models = {}

function sync(model, items) {
    for (let i = 0; i < items.length; i++) {
        if (i < model.count)
            model.set(i, items[i])
        else
            model.append(items[i])
    }
    if (model.count > items.length)
        model.remove(items.length, model.count - items.length)
}

function attach(name, model) {
    models[name] = model
    sync(model, data[name])
}

function publish(name) {
    if (models[name])
        sync(models[name], data[name])
}
