# Safety and security

## Reporting a problem

For a problem that someone could misuse, do not open an issue: everybody can read those. Open the repository's
[Security tab](../../security) and choose **Report a vulnerability**. Only those who look after the program can read that.

For anything else, open an [issue](../../issues). Leave out keys, scans and personal details in both. Only the newest
version is looked after: see whether the problem is still there.

## What the program guards

- **Your API key**, if you use the assistant with one, is kept in the Windows Credential Manager, not in a file. The
  program never shows it again, sends it only to Anthropic (`api.anthropic.com`), and removes it where you entered it.
  Programs that run under your Windows account can read it there.
- **The page and the commands** on port 8317 can be reached from this computer only. Requests that come from other
  websites are refused. Any program on this computer can use them.
- **A phone or tracker on the scanner** ([docs/addon.md](docs/addon.md)) is heard on port 8327, only while that is switched on
  and only from this computer. Its `network` setting also lets everybody on the same network send places, without a password.
  They can lead the scan astray but reach nothing else.
- **What agents may do.** [docs/agents.md](docs/agents.md) says what an agent has to ask first. These questions guard against
  mistakes. They do not hold back an agent that has a shell or file tools of its own.
- **Your scans** stay on this computer. Only when you use an agent do pictures, and the names of scans, go to the agent you
  chose. Delete moves scans to the Recycle Bin.

## The scanner

- **Do not look into it** while its lights are on, and do not point it at faces or animals. It has bright white and
  infrared light.
- The program only changes settings that are gone when the scanner is unplugged. It never writes the scanner's
  calibration, memory or firmware.
- If the program cannot confirm that the lights are off, it says so. Unplugging the scanner always turns them off.

Worth reporting above all: lights that come on or stay on by themselves, a way to reach the program from another
computer or website, a key that turns up somewhere else, a scan that is lost, and anything that writes to the scanner's
memory.

## Downloads

Releases are not signed. Each has a `SHA256SUMS.txt`: `Get-FileHash FILE.zip` must give the same number.
