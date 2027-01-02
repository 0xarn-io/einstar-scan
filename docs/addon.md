# A phone or tracker on the scanner

The scanner has no sensor for its own movement. Einstar Scan finds its place from what the cameras see, and loses it when
they see too little. Something fixed to the scanner that knows roughly where it is may help to find the place again.

**Nobody has tried this with a real phone or tracker yet.** It was tried with simulated places on recorded scans, and the
phone's page with a pretend phone. The steps below follow Google's documentation. If you try it, please
[tell us](../../../issues) how it went, also when it did not work.

It is off until you switch it on, and then stays on until you switch it off, also after the program was started again. It is
asked only once the place is lost and the scanner's own search finds nothing, and it only says where to look: what the scanner
sees still decides. So it does not make a scan more exact, and over ground that was not scanned yet it cannot help.

How much it helped in the simulation depends on the scan. Pieces of four recorded scans were blanked out, so that the place was
lost. With a simulated device that went astray by 3 cm for each metre of way, 340 frames of 347 were placed instead of 100 on the
best of them, and on the others 231 instead of 178, 433 instead of 414, and 326 instead of 313. At 10 cm for each metre it
made almost no difference. A fifth scan, which had lost its place by itself, gained 2 frames of 480. Expect less from a real
device: the simulated places came from the same scans.

## An Android phone

You need a phone that [Google lists for AR](https://developers.google.com/ar/devices), with Chrome and "Google Play Services
for AR", a USB cable that carries data, and `adb` from Google's
[Platform Tools](https://developer.android.com/tools/releases/platform-tools) on the computer.

1. Fix the phone firmly to the scanner, without covering the scanner's cameras, lights or buttons. The phone's back camera has to
   look into the room, not at the object and not at a bare wall. The object has to stand still in the room: on a turntable this
   cannot work.
2. Start Einstar Scan, open **Preferences** > **Phone or tracker** and tick **Phone or tracker on the scanner**. Without the
   window the command `outside.use` with `{"on": true}` does the same.
3. Switch on USB debugging in the phone's developer options, connect it, and allow this computer when the phone asks. Then run the
   next line, again each time the cable was out:

```powershell
adb reverse tcp:8327 tcp:8327
```

4. Open `http://localhost:8327` in Chrome on the phone, press Start, allow the camera, and leave the page open. The page sends only
   where the phone is, no pictures.
5. Scan something with a clear shape for about ten seconds, and turn the scanner to and fro, sideways and about its own
   axis. The program finds out by itself how the phone sits. Then the page on the phone should say "Helps to find the place".
   The page in Preferences says the same, and `outside.read` tells more.

When you are done, take away the tick of step 2, and switch USB debugging off again if you do not need it.

Took the phone off, or turned it on its holder? Press **Forget how it sits** on the same page (`outside.forget`) and do step 5
again.

**iPhone:** Safari does not tell web pages where the phone is, and there is no app for this from us. Somebody would have to write
one that sends places in the form below.

## Anything else

Send one JSON object per UDP datagram to port 8327 of the computer, or a list of them, 30 times a second or more:

```json
{"t": 12.345, "p": [0.1, 1.2, -0.3], "q": [0, 0, 0, 1], "c": 1, "n": 0}
```

| | |
|---|---|
| `t` | Seconds on the sender's own clock, which has to run evenly |
| `p` | Where the device is, in metres, in a right-handed space that stands still |
| `q` | How it is turned in that space, as x, y, z, w |
| `c` | From 0, no idea, to 1. May be left out |
| `n` | Another whole number whenever earlier places do not go with the new ones any more. May be left out |

The program finds out how the device sits, its delay, and a scale that is a little off. Agents can give places with
`outside.feed`.

## Who can send

While it is on, port 8327 is open for this computer only. A phone on the cable counts as this computer.

**Also from the network**, on the same page, or `outside.use` with `"network": true`, opens it for UDP from **everybody who can
reach the computer**, on all its networks, without a password. The window asks before, and an agent has to ask you first. It is
off again when you switch the add-on off or start the program anew, and Windows may ask whether to let the program through. Use
it only in a network you trust. Someone there cannot give commands, switch lights, or read or change a file. But they can:

- keep your device from helping, or make the program look anew for how it sits;
- while the place is lost, send the program to a wrong place that looks the same, on things with equal parts such as ribs or
  two like ends. Frames can then be added in the wrong spot.

While it is open, the page says who is sending, as `outside.read` does in `from`.
