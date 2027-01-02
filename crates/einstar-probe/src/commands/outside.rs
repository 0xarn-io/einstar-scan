//! What is fixed to the scanner and says where it is: a phone or a tracker. See `outside`.

use super::*;
use crate::outside;

/// Most places in one go.
const MOST: usize = 1000;

pub fn told() -> Value {
    at_least(json!({
        "on": typed("boolean", "Places from outside are listened to"),
        "network": typed("boolean", "Also from anybody on the same network, not only from this computer and a phone on its cable"),
        "rate": typed("integer", "Places per second lately"),
        "ready": typed("boolean", "It is known how the device is fixed to the scanner, so its places help"),
        "say": typed("string", "How it stands, in words"),
        "from": { "type": ["string", "null"], "description": "Who sends: this computer, which a phone on its cable counts as, or an address in the network. Null while nobody does" },
    }))
}

pub fn use_takes() -> Value {
    object(
        json!({
            "on": typed("boolean", "Listen to it"),
            "network": typed("boolean", "Also takes places from anybody on the same network, by UDP and without a password. Only for a network the person trusts, and ask them first. Off unless given, and off again when the program starts"),
        }),
        &["on"],
    )
}

pub fn use_it(s: &mut State, _: &Path, p: &Value) -> Answer {
    s.outside.on = p["on"] == true;
    s.outside.network = s.outside.on && p["network"] == true;
    if !s.outside.on {
        (s.outside.rate, s.outside.ready) = (0, false);
        s.outside.say.clear();
        s.outside.from = None;
    }
    Ok(s.outside.json())
}

pub fn read_gives() -> Value {
    let mut all = told();
    let more = json!({
        "port": typed("integer", "Where it listens: UDP for programs, and a page for a phone"),
        "mount": { "type": ["object", "null"], "description": "How the device sits: its place from the scanner's view as nine numbers of a rotation, row by row, and a shift in mm, how many seconds late it speaks, and its scale. Null while that is not known" },
        "left_mm": { "type": ["number", "null"], "description": "What is typically left between the scanner's and the device's movement" },
        "left_deg": { "type": ["number", "null"], "description": "The same for turns" },
        "helped": typed("integer", "Times the place was found again because of it since the program started"),
    });
    for (name, v) in more.as_object().into_iter().flatten() {
        all["properties"][name] = v.clone();
    }
    all
}

pub fn read(env: &Env, _: &Value) -> Answer {
    let told = env.shared.lock().outside.clone();
    Ok(env.shared.outside.json(&told))
}

pub fn feed_takes() -> Value {
    let one = at_least(json!({
        "t": typed("number", "Seconds on a clock of your own that runs evenly"),
        "p": numbers(3, "Where the device is, in metres, in a right-handed space that stands still"),
        "q": numbers(4, "How it is turned, as x, y, z, w"),
    }));
    object(json!({ "places": list(one, 1, MOST, "Oldest first. Each may also have c, from 0 for no idea to 1, and n, another number whenever earlier places do not go with the new ones any more") }), &["places"])
}

pub fn feed_gives() -> Value {
    at_least(json!({ "taken": typed("integer", "Places taken") }))
}

pub fn feed(env: &Env, p: &Value) -> Answer {
    if !env.shared.lock().outside.on {
        return no(Kind::Conflict, "Places from outside are not listened to", "outside.use switches that on");
    }
    let places = p["places"].as_array().into_iter().flatten().map(outside::read_one).collect::<Result<Vec<_>, _>>();
    match places {
        Ok(fixes) => {
            env.shared.outside.heard(&fixes, None);
            Ok(json!({ "taken": fixes.len() }))
        }
        Err(e) => no(Kind::Bad, format!("One of these places cannot be used: {e}"), ""),
    }
}

pub fn forget(env: &Env, _: &Value) -> Answer {
    env.shared.outside.forget();
    Ok(env.shared.lock().outside.json())
}
