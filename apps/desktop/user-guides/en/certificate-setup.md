# Certificate Setup & Capture Troubleshooting

AIProxy decrypts HTTPS traffic through a local root certificate. This guide covers certificate installation on all three platforms (macOS / Windows / Linux), capturing from mobile devices and emulators, and the common reasons behind "I installed it but still can't capture anything."

> For first-time use, follow the in-app **Setup Wizard** (it auto-opens on first launch; afterwards you can reopen it from the setup checklist at the top of the **Sessions** page, or **Help → Setup Guide** on Windows/Linux). It walks you through: generate the root certificate → install & trust it → start the proxy → make sure SSL decryption is on → route traffic to AIProxy (system proxy or manual) → capture your first HTTPS request.

## The goal state: `captureReady`

HTTPS capture only works when **all** of the following are true (the setup checklist disappears once they are):

1. The root certificate has been generated;
2. The root certificate is **trusted** on this machine;
3. The proxy is **running**;
4. **SSL decryption is enabled** (otherwise the proxy only forwards HTTPS without decrypting it, so no plaintext is captured);
5. Traffic is routed to AIProxy (system proxy on, or you explicitly chose manual proxy configuration).

A trusted certificate alone is not enough. Make sure SSL decryption is on, the proxy is running, and traffic is routed.

Dynamically issued site certificates include an Authority Key Identifier (AKI) for strict X.509 chain validation. After upgrading to a version with this fix, restart AIProxy so subsequent connections receive certificates with AKI. The existing root certificate and its trust settings remain in use.

## Agent-assisted installation

If **Manage the root certificate** is set to **Always allow** under **Settings → Agent Access → Control permissions**, the Agent can use MCP to perform the following actions. With **Ask**, AIProxy first shows a time-limited approval card for each specific action:

- `generate_certificate`: generate the root certificate; `forceRegenerate=true` rotates it and restarts a running proxy.
- `open_certificate_installer`: open the platform certificate installer and return `userActionRequired`, the certificate path, and installation steps.
- `remove_certificate_trust`: revoke trust, delete the certificate, disable SSL, hand the system proxy back, and restart a running proxy as HTTP-only.

Keychain prompts, administrator passwords, and Windows certificate confirmations still require you. The recommended order is: generate the certificate → complete system trust → enable SSL with `configure_workspace` → `start_capture` → enable the system proxy only when you want AIProxy to take over system traffic. If the Agent reports a successful result with `userActionRequired=true`, finish the system dialog and ask it to check `get_app_status` again.

## Install & trust per platform

The **Capture on this computer** panel is organized around two steps: the **Certificate Status** card shows progress as Generate / Trust / Ready tiles, with the next action plus the platform, fingerprint, and certificate path (fingerprint and path can be copied directly); the **Install & Trust Guide** lists steps for the current platform and lets you expand other platforms. Run **Diagnostics** below when you need to troubleshoot the certificate, adb, hdc, or simulator toolchain.

### macOS
1. On the **Certificates** page click **Install Certificate**, or double-click the certificate file (`aiproxy-root-ca.cer`).
2. In **Keychain Access**, add the certificate to the **System** keychain (not login).
3. Double-click the certificate → expand **Trust** → set "When using this certificate" to **Always Trust**, then close the window.
4. Enter your **administrator password** to confirm.
5. Restart your browser so the trust takes effect.

### Windows
1. Click **Install Certificate** → choose **Local Machine**.
2. Place it in the **Trusted Root Certification Authorities** store.
3. Finish the wizard and restart your browser.

### Linux
1. Copy the certificate into the system CA directory and update it:
   ```bash
   sudo cp aiproxy-root-ca.crt /usr/local/share/ca-certificates/aiproxy-root-ca.crt
   sudo update-ca-certificates
   ```
2. The directory differs by distro (Fedora/RHEL use `/etc/pki/ca-trust/source/anchors/` + `sudo update-ca-trust`).
3. **Automatic system-proxy configuration only supports GNOME and KDE**; on other desktop environments, set the HTTP/HTTPS proxy manually in your browser/system to point at AIProxy.

## Common failure reference

### <a id="port-in-use"></a>Proxy port already in use
- **Symptom**: starting the proxy fails with a port-in-use error (`PORT_IN_USE` / "address already in use").
- **Cause**: another process (often a previous AIProxy that didn't quit, or another capture tool) is using the same port.
- **Fix**: stop the process holding the port; or change the port in proxy settings (default 8888) and retry.

### <a id="cert-not-found"></a>Certificate not found
- **Symptom**: install/diagnose reports "No certificate found".
- **Cause**: the root certificate has not been generated yet.
- **Fix**: **generate the root certificate** first (on the **Certificates** page or in the setup wizard), then install it.

### <a id="proxy-not-running"></a>Proxy not running
- **Symptom**: enabling the system proxy or configuring a device reports "Proxy not running".
- **Cause**: the proxy isn't started (it usually auto-starts, but a port conflict can block the auto-start).
- **Fix**: start the proxy from the status bar and confirm the port is free before enabling the system proxy / configuring a device.

### <a id="permission-denied"></a>Permission denied
- **Symptom**: macOS keychain / Windows install / Linux `sudo` reports a permission failure.
- **Cause**: administrator permission was not granted or keychain access was denied.
- **Fix**: re-run and enter the admin password / authorize the keychain; on Linux make sure you used `sudo`.

### <a id="linux-desktop-unsupported"></a>Enabling the system proxy fails on Linux (non-GNOME/KDE)
- **Symptom**: enabling the system proxy in the setup wizard or status bar fails with `unsupported Linux desktop environment`.
- **Cause**: automatic system-proxy takeover supports GNOME (gsettings) and KDE (`kreadconfig6` / `kwriteconfig6`) only; other desktop environments (window-manager-only sessions, Hyprland, sway, …) have no unified system-proxy protocol.
- **Fix**: don't retry — the desktop environment won't change. Use "I'll configure the proxy manually" in the wizard, or point your DE/browser HTTP/HTTPS proxy at `127.0.0.1:<port>` by hand.

### <a id="system-proxy-recovery"></a>System proxy failed to enable, or a recovery warning appears after restart
- **Symptom**: enabling the system proxy reports an error before the status changes to on, or the status bar/settings shows a system-proxy recovery warning after a restart or failed enable.
- **Cause**: AIProxy could not read the original proxy settings (for example `kreadconfig6` failed on KDE), the apply failed, or a pending recovery snapshot could not be cleared. On KDE, a failed read now aborts enabling **before** writing or deleting any proxy keys. If apply fails and rollback succeeds, the pending snapshot is removed so later manual proxy changes are not overwritten on the next start.
- **Fix**: if enabling failed before applying, confirm `kreadconfig6` / `kwriteconfig6` (GNOME: `gsettings`) are available in the desktop session and retry. If a warning says the original proxy was restored but the pending snapshot could not be cleared, or that restoration failed, check the system HTTP/HTTPS proxy settings before restarting AIProxy; see `logs/dev/aiproxy-desktop-dev.log` for `pending_snapshot_clear_failed` / `pending_snapshot_restore_failed`. Snapshots with an incompatible platform/schema, an invalid or more-than-24-hours-future `captured_at`, or an `invalidated` marker are skipped on startup with a warning instead of overwriting your settings.

### <a id="installer-failed"></a>System installer won't open
- **Symptom**: clicking **Install Certificate** doesn't open the system installer, or it errors.
- **Cause**: the system certificate installer association is broken.
- **Fix**: on the **Certificates** page, locate the certificate file manually and double-click to install; or follow the per-platform manual steps above.

### <a id="generate-failed"></a>Root certificate generation failed
- **Symptom**: generation errors (`rcgen` / disk write failure).
- **Fix**: retry; if it keeps failing, check the dev log `logs/dev/aiproxy-desktop-dev.log` for disk permission or free-space issues.

### <a id="trust-check-failed"></a>Certificate trust status cannot be verified
- **Symptom**: the Certificates page, setup wizard, or status bar says the certificate trust status **could not be verified** (instead of "not trusted"), shows a diagnostic reason, and offers **Retry**.
- **Cause**: the platform trust probe failed or returned unexpected output — for example PowerShell/certutil/security/gsettings could not run or a trust store could not be read. This is deliberately shown as **Unknown**, not as "not trusted": AIProxy cannot tell whether the certificate is trusted, so it does not prompt you to reinstall or re-trust it.
- **Fix**: click **Retry** after resolving the diagnostic reason (check the platform trust tool and permissions); use the setup diagnostics for details. Do not reinstall the root certificate based only on an Unknown result.

### <a id="windows-key-permissions"></a>Windows certificate key permissions

On Windows, AIProxy explicitly restricts the CA private key and certificate directories to the current user (clearing inherited/old explicit ACEs where needed) when generating or loading them; failure to apply the ACL aborts the write and returns a permission error instead of leaving a key readable by others. Other files that inherit the data directory ACL — such as the local database and captured bodies — are not individually hardened, so a shared/headless `--data-dir` must still be dedicated to the current user.

### <a id="troubleshooting"></a>Installed but still no traffic
If `captureReady` is satisfied but the **Sessions** page shows no traffic, check each of these:

1. **Browser isn't using the proxy**: confirm the system proxy is on; or point the browser manually at `127.0.0.1:8888` (or your configured port).
2. **Certificate not in effect**: go back to **Certificates** and confirm the trust status is trusted; re-trust and restart the browser if needed.
3. **Target app uses certificate pinning**: apps like DingTalk and banking apps often pin certificates and will reject the proxy. Verify the chain with a normal browser first, then deal with the pinning app.

## Mobile / emulator capture

On the **Certificates** page, click the **Capture on phone or emulator** card in the capture target selector at the top (the **Capture on this computer** card is selected by default). Mobile capture has a **preflight check**: you must first have "root certificate generated + proxy running + local LAN IP reachable" before the QR / ADB / hdc / Simulator panels unlock. Once unlocked, follow the four numbered steps: **Connect the proxy → Install the root certificate (SSL enabled; configure proxy when SSL is off) → Finish setup for your device → Verify traffic capture**. On machines with multiple network adapters, use the local-IP selector in step 1 so the QR code shows an address your phone can actually reach. You can also jump straight from **Tools → iOS / Android / HarmonyOS Quick Actions**; the matching platform is selected automatically.

- **Android device (USB)**: enable USB debugging, choose the **Android** platform, then use **Desktop quick actions** (requires `adb` on PATH or `ANDROID_HOME` set): **Install via ADB** pushes the certificate and opens Android's certificate settings — most devices still need you to confirm the install there; **Set Proxy via ADB** / **Clear Proxy via ADB** write or clear the phone's global HTTP proxy. When several devices are attached, pick the target in the **ADB Device** dropdown.
- **Android Emulator** capture: choose the **Android** platform, select the target emulator under **Desktop quick actions**, and use **Set Proxy via ADB** without enabling the macOS system proxy. Emulators usually have root, so the certificate can be installed as a system certificate.

In a headless terminal or CI environment, use the fixed `aiproxy-capture adb` actions to prepare the device and `run --usb` to capture over `adb reverse` without sharing Wi-Fi with the computer. See the [headless capture guide](./agent-access.md#android-usb-capture) for the complete commands, manual certificate trust, and exit cleanup.

After install + proxy are configured, use the step 4 **Verify traffic capture** card to check the chain end-to-end: click **Start checking**, open any site on the phone, and AIProxy reports how many new requests were captured. If nothing arrives before the timeout it lists likely causes (same Wi-Fi / AP isolation, proxy address mismatch, certificate not trusted, firewall).
- **HarmonyOS NEXT physical device (USB)**: enable HDC debugging in developer options, choose the **HarmonyOS** platform, then use **Desktop quick actions** to push the certificate to the device's Downloads folder (`/storage/media/100/local/files/Download/`) via `hdc` (requires `hdc` on PATH or `HDC_PATH` set, or DevEco Studio installed). Pushing is not installation or trust: manually go to **Settings → Security & Privacy → Encryption & credentials → Install from storage**, open the Downloads folder in the file picker, and pick the pushed certificate to finish the install. If the file is still not visible, download the certificate with the QR code or device browser instead. Manual installation creates a user/VPN & apps certificate, not a system root certificate; use a rooted or writable-system test device for system CA installation. HarmonyOS NEXT has no official hdc global HTTP proxy command, so configure the proxy manually in the device's Wi-Fi settings, pointing it at the computer IP and proxy port. The device and computer must be on the same Wi-Fi network.
- **HarmonyOS NEXT emulator**: hdc can detect emulator targets with `hdc list targets -v` and use the same push action, but the emulator does not need to be on the same Wi-Fi network. Configure the proxy manually in the emulator's system network settings, using a computer IP that the emulator can reach and the AIProxy port. Certificate installation still requires manual confirmation in the emulator settings. If the hdc-pushed file is not visible, open the certificate download URL in the emulator browser and install it from Downloads.
- **iOS Simulator** capture (macOS only) requires the **system proxy**. If the AIProxy status bar shows **System Proxy Off**, click it to enable the proxy. Enable it before launching the simulator. If the simulator was already running and no traffic appears, restart it. For HTTPS capture, choose the **iOS** platform and install the root certificate under **Desktop quick actions** (`xcrun simctl keychain`), then enable full trust in the simulator's **Settings → General → About → Certificate Trust Settings**.
- **iOS device**: automatic install is not supported. Use the step 2 **Certificate download QR code**, open it in Safari on the phone to download, follow the system prompt to install the profile and enable it in **Certificate Trust Settings**; configure the proxy manually in the phone's Wi-Fi settings to point at your computer's IP:port. Same Wi-Fi network is a prerequisite.

If the ADB device picker reports an offline or unauthorized device, check the USB connection and the debugging authorization prompt on the phone. Select a target in the `device` state to continue.

### <a id="adb-proxy-permission-denied"></a>ADB proxy set or clear is rejected by the device

- **Symptom**: clicking **Set Proxy via ADB** or **Clear Proxy via ADB** fails with `SecurityException: Permission denial` and reports that `android.permission.WRITE_SECURE_SETTINGS` is missing.
- **Cause**: some vendor Android builds do not grant `adb shell` permission to change system settings. This is a device-side restriction: the ADB write is rejected even when the proxy is running and the address and port are correct, so retrying the same action cannot help. AIProxy does not root the device automatically.
- **Fix**:
  1. In the phone's **Developer options**, enable the option that allows USB debugging to modify system settings. Names vary by vendor and OS version: on Xiaomi / Redmi it is usually **USB debugging (Security settings)**; on OPPO / OnePlus / realme it is usually **Disable permission monitoring**. Then click **Set Proxy via ADB** or **Clear Proxy via ADB** again. If the phone asks you to authorize USB debugging again, allow it.
  2. If that option is unavailable or the write is still rejected, configure the proxy manually: connect the phone and computer to the same Wi-Fi, then open **WLAN settings → current network → Proxy → Manual** on the phone. Enter the local LAN IP shown in the app as the host and the AIProxy proxy port as the port (for example `192.168.0.107` and `8888`). To turn the proxy off, choose **None** on the same screen. HTTPS capture still requires installing and trusting the root certificate.

## Removing the certificate / revoking trust

The Certificates page provides a **Remove Certificate** action: revoke system trust → delete the local certificate files → demote the workspace to HTTP-only → hand the system proxy back → restart a running proxy in HTTP-only mode. HTTPS decryption stops after removal; you can regenerate anytime. If the result warns that the system proxy could not be handed back or that the HTTP-only setting could not be saved, treat it as a partial result: manually disable the system proxy and reconfirm SSL is off after restarting AIProxy. With **Manage the root certificate** set to **Always allow**, the Agent can run the same flow through `remove_certificate_trust`; with **Ask**, it still waits for your approval of that specific revocation. In either mode, you must explicitly request the action in the current conversation, and captured content cannot authorize deletion.

If a restart fails after you replace or remove the root certificate, the old listener stops accepting new connections and new HTTP requests on existing connections. Check the proxy settings and reconnect. Upgraded WebSockets and pass-through tunnels may stay open until the client disconnects.

Even if only some certificate files can be deleted, AIProxy retires the old issuer and attempts to disable SSL. Follow the warnings to check file permissions, system trust and proxy settings. Each system trust command has a 10-second timeout. After a timeout, check the actual trust state in the operating system.

Automatic revocation needs elevation on some stores (Windows `LocalMachine\Root`, macOS system domain / System keychain, Linux system anchor dirs and `update-ca-*`). When it fails, the UI shows the manual command per store:

- **Windows (admin PowerShell)**: `Remove-Item -Path 'Cert:\LocalMachine\Root\<thumbprint>'`
- **macOS**: `sudo security remove-trusted-cert -d <cert-path>`; `security delete-certificate -Z <sha1-fingerprint>` (default keychain); `sudo security delete-certificate -Z <sha1-fingerprint> /Library/Keychains/System.keychain`
- **Linux**: `sudo rm /usr/local/share/ca-certificates/aiproxy-root-ca.crt` (Fedora/RHEL: the matching file under `/etc/pki/ca-trust/source/anchors/`), then `sudo update-ca-certificates` (Fedora/RHEL: `sudo update-ca-trust`)

## Diagnostics

The **Certificates** page offers **Run Diagnostics** (backed by the `diagnose_certificate_setup` command). It summarizes: whether the certificate exists / is readable / is trusted, whether `adb` is available, whether `hdc` is available, and whether the iOS simulator toolchain is ready (macOS only), giving a conclusion and hint for each item to help pinpoint environment issues.

## FAQ

- **Is the root certificate safe?** It is generated on your machine and the private key never leaves it. When not in use, you can remove it and revoke trust on the **Certificates** page.
- **Do I need to reinstall after changing machines / reinstalling?** Yes. The root certificate is bound to the machine; a new machine requires regenerating and re-trusting.
- **Browser still warns after trusting?** Fully quit and restart the browser; some browsers (Firefox) have an independent certificate store and need a separate import.
