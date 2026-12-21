import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.UiAutomation;
import android.graphics.Rect;
import android.net.LocalServerSocket;
import android.net.LocalSocket;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.util.Xml;
import android.view.Display;
import android.view.accessibility.AccessibilityNodeInfo;
import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.concurrent.TimeoutException;
import org.xmlpull.v1.XmlSerializer;

// Runs as the authorized ADB shell. Only tree reads and graceful shutdown are supported.
public final class RasInspector {
    private static UiAutomation ui;
    private static Handler watchdog;
    private static final Runnable expire = () -> System.exit(0);
    private static final int MAX_BYTES = 16 * 1024 * 1024;
    private static int count;

    private static UiAutomation connect(Looper looper) throws Exception {
        Class<?> connection = Class.forName("android.app.UiAutomationConnection");
        Class<?> binder = Class.forName("android.app.IUiAutomationConnection");
        UiAutomation automation = UiAutomation.class.getConstructor(Looper.class, binder)
            .newInstance(looper, connection.getConstructor().newInstance());
        UiAutomation.class.getMethod("connect", int.class).invoke(automation,
            UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES);
        AccessibilityServiceInfo info = automation.getServiceInfo();
        info.flags |= AccessibilityServiceInfo.FLAG_REPORT_VIEW_IDS
            | AccessibilityServiceInfo.FLAG_INCLUDE_NOT_IMPORTANT_VIEWS;
        automation.setServiceInfo(info);
        return automation;
    }

    private static String clean(CharSequence value) {
        if (value == null) return "";
        String text = value.toString();
        for (int i = 0; i < text.length(); i++) {
            char c = text.charAt(i);
            if (c < 32 && c != '\n' && c != '\r' && c != '\t') text = text.replace(c, ' ');
        }
        return text;
    }

    private static void writeNode(XmlSerializer xml, AccessibilityNodeInfo node,
            int index, int depth, Rect display) throws IOException {
        if (++count > 10000 || depth > 128) throw new IOException("UI tree too large");
        Rect bounds = new Rect();
        node.getBoundsInScreen(bounds);
        if (!bounds.intersect(display)) bounds.setEmpty();
        boolean hidden = node.isPassword();
        xml.startTag(null, "node")
            .attribute(null, "index", Integer.toString(index))
            .attribute(null, "text", hidden ? "" : clean(node.getText()))
            .attribute(null, "resource-id", clean(node.getViewIdResourceName()))
            .attribute(null, "class", clean(node.getClassName()))
            .attribute(null, "package", clean(node.getPackageName()))
            .attribute(null, "content-desc", hidden ? "" : clean(node.getContentDescription()))
            .attribute(null, "checkable", Boolean.toString(node.isCheckable()))
            .attribute(null, "checked", Boolean.toString(node.isChecked()))
            .attribute(null, "clickable", Boolean.toString(node.isClickable()))
            .attribute(null, "enabled", Boolean.toString(node.isEnabled()))
            .attribute(null, "focusable", Boolean.toString(node.isFocusable()))
            .attribute(null, "focused", Boolean.toString(node.isFocused()))
            .attribute(null, "scrollable", Boolean.toString(node.isScrollable()))
            .attribute(null, "long-clickable", Boolean.toString(node.isLongClickable()))
            .attribute(null, "password", Boolean.toString(hidden))
            .attribute(null, "selected", Boolean.toString(node.isSelected()))
            .attribute(null, "bounds", bounds.toShortString())
            .attribute(null, "drawing-order", Integer.toString(node.getDrawingOrder()))
            .attribute(null, "hint", hidden ? "" : clean(node.getHintText()));
        for (int i = 0; i < node.getChildCount(); i++) {
            AccessibilityNodeInfo child = node.getChild(i);
            if (child == null) continue;
            try {
                if (child.isVisibleToUser()) writeNode(xml, child, i, depth + 1, display);
            } finally {
                child.recycle();
            }
        }
        xml.endTag(null, "node");
    }

    private static synchronized byte[] snapshot() throws Exception {
        watchdog.removeCallbacks(expire);
        watchdog.postDelayed(expire, 60000);
        // A short quiet period catches navigation without blocking on perpetual animations.
        try {
            ui.waitForIdle(60, 240);
        } catch (TimeoutException ignored) {}
        if (Build.VERSION.SDK_INT >= 34) ui.clearCache();
        AccessibilityNodeInfo root = ui.getRootInActiveWindow();
        if (root == null) throw new IOException("No active Android window");
        try {
            Class<?> manager = Class.forName("android.hardware.display.DisplayManagerGlobal");
            Object instance = manager.getMethod("getInstance").invoke(null);
            Display display = (Display) manager.getMethod("getRealDisplay", int.class).invoke(instance, 0);
            Rect area = new Rect(0, 0, display.getWidth(), display.getHeight());
            ByteArrayOutputStream data = new ByteArrayOutputStream();
            XmlSerializer xml = Xml.newSerializer();
            xml.setOutput(data, "UTF-8");
            xml.startDocument("UTF-8", true);
            xml.startTag(null, "hierarchy").attribute(null, "rotation", Integer.toString(display.getRotation()));
            count = 0;
            writeNode(xml, root, 0, 0, area);
            xml.endTag(null, "hierarchy");
            xml.endDocument();
            if (data.size() > MAX_BYTES) throw new IOException("UI dump too large");
            return data.toByteArray();
        } finally {
            root.recycle();
        }
    }

    private static void serve(LocalSocket socket) {
        try (LocalSocket client = socket) {
            InputStream in = client.getInputStream();
            DataOutputStream out = new DataOutputStream(client.getOutputStream());
            for (;;) {
                int op = in.read();
                if (op == 'Q') {
                    System.exit(0);
                }
                if (op != 'D') return;
                byte[] data = snapshot();
                out.writeInt(data.length);
                out.write(data);
                out.flush();
            }
        } catch (Exception e) {
            // Connection loss or window teardown: the next read opens a new channel.
        }
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        HandlerThread events = new HandlerThread("ras-events");
        events.start();
        watchdog = new Handler(events.getLooper());
        watchdog.postDelayed(expire, 60000);
        try (LocalServerSocket server = new LocalServerSocket("ras_inspector_v1")) {
            ui = connect(events.getLooper());
            for (;;) {
                LocalSocket client = server.accept();
                int uid = client.getPeerCredentials().getUid();
                if (uid != 2000 && uid != 0) {
                    client.close();
                    continue;
                }
                new Thread(() -> serve(client), "ras-reader").start();
            }
        }
    }
}
