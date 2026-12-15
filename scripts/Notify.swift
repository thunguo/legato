import AppKit
import UserNotifications

// The Runtime can outlive all windows. Keep notification payloads generic and
// only allow a local session number and workspace ID to be passed back to the desktop.
final class Delegate: NSObject, NSApplicationDelegate, UNUserNotificationCenterDelegate {
    func applicationDidFinishLaunching(_ notification: Notification) {
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        let arg = CommandLine.arguments.dropFirst().first ?? ""
        if arg == "permission" {
            center.requestAuthorization(options: [.alert, .sound]) { allowed, _ in
                exit(allowed ? 0 : 1)
            }
        } else if valid(arg) {
            let content = UNMutableNotificationContent()
            content.title = "Legato"
            content.body = arg.hasPrefix("inbox:") ? "自动化正在等待你的决定" : "自动化已有新结果"
            center.add(UNNotificationRequest(identifier:arg,content:content,trigger:nil)) { error in
                DispatchQueue.main.asyncAfter(deadline:.now() + 1) { exit(error == nil ? 0 : 1) }
            }
        }
        if arg != "permission" { DispatchQueue.main.asyncAfter(deadline:.now() + 10) { exit(0) } }
    }
    func valid(_ key:String) -> Bool {
        let fields = key.split(separator:":",omittingEmptySubsequences:false)
        guard fields.count == 3, fields[2] == "default" || UUID(uuidString:String(fields[2])) != nil else { return false }
        return ["run","inbox"].contains(String(fields[0])) && (Int(fields[1]) ?? 0) > 0
    }
    func userNotificationCenter(_ center:UNUserNotificationCenter,willPresent notification:UNNotification,withCompletionHandler done:@escaping (UNNotificationPresentationOptions)->Void) {
        done([.banner,.list])
    }
    func userNotificationCenter(_ center:UNUserNotificationCenter,didReceive response:UNNotificationResponse,withCompletionHandler done:@escaping ()->Void) {
        let key = response.notification.request.identifier
        if valid(key) {
            let file = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support/com.legato.app/notification-target")
            try? key.write(to:file,atomically:true,encoding:.utf8)
            let host=Bundle.main.bundleURL.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            NSWorkspace.shared.openApplication(at:host,configuration:.init(),completionHandler:nil)
        }
        done()
    }
}
let app=NSApplication.shared
let delegate=Delegate()
app.delegate=delegate
app.run()
