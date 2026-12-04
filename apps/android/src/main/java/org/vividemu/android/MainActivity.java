package org.vividemu.android;

import android.app.Activity;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public class MainActivity extends Activity {
    private static final int PICK_PE = 1;
    private final ExecutorService worker = Executors.newSingleThreadExecutor();
    private TextView status;
    private Button probe, inspect;
    private volatile Process child;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        LinearLayout panel = new LinearLayout(this);
        panel.setOrientation(LinearLayout.VERTICAL);
        int pad = Math.round(20 * getResources().getDisplayMetrics().density);
        panel.setPadding(pad, pad, pad, pad);
        probe = button(panel, "Run CPU probe", v -> runHost(null));
        inspect = button(panel, "Inspect a PE file", v -> {
            Intent pick = new Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*");
            pick.addCategory(Intent.CATEGORY_OPENABLE);
            startActivityForResult(pick, PICK_PE);
        });
        status = new TextView(this);
        status.setTextIsSelectable(true);
        status.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        status.setPadding(0, pad, 0, 0);
        panel.addView(status);
        ScrollView scroll = new ScrollView(this);
        scroll.addView(panel);
        setContentView(scroll);
        runHost(null);
    }

    private Button button(LinearLayout parent, String label, View.OnClickListener action) {
        Button b = new Button(this);
        b.setText(label);
        b.setOnClickListener(action);
        parent.addView(b);
        return b;
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == PICK_PE && result == RESULT_OK && data != null && data.getData() != null) {
            runHost(data.getData());
        }
    }

    private void runHost(Uri file) {
        probe.setEnabled(false);
        inspect.setEnabled(false);
        status.setText(file == null ? "Running CPU probe…" : "Reading PE file…");
        worker.execute(() -> {
            String result;
            try {
                result = execute(file);
            } catch (Exception e) {
                result = "Host error: " + e.getMessage();
            }
            String text = result;
            runOnUiThread(() -> {
                if (isDestroyed()) return;
                status.setText(text);
                probe.setEnabled(true);
                inspect.setEnabled(true);
            });
        });
    }

    private String execute(Uri file) throws Exception {
        File libs = new File(getApplicationInfo().nativeLibraryDir);
        File box = new File(libs, "libbox64.so");
        List<String> command = new ArrayList<>();
        if (box.isFile()) command.add(box.getPath());
        command.add(new File(libs, "libvictory_host.so").getPath());
        command.add(file == null ? "probe" : "inspect");
        ProcessBuilder builder = new ProcessBuilder(command);
        builder.environment().put("BOX64_LOG", "0");
        builder.environment().put("BOX64_NOBANNER", "1");
        // Box64 can emit its own stderr during startup. Keep it out of the
        // successful report and retain it for failed launches.
        File errors = File.createTempFile("host-", ".log", getCacheDir());
        try {
            builder.redirectError(errors);
            Process p = builder.start();
            child = p;
            if (Thread.currentThread().isInterrupted()) throw new InterruptedException();
            try (OutputStream stdin = p.getOutputStream()) {
                if (file != null) {
                    try (InputStream in = getContentResolver().openInputStream(file)) {
                        if (in == null) throw new IOException("Could not open document");
                        byte[] buf = new byte[65536];
                        int n;
                        long size = 0;
                        while ((n = in.read(buf)) != -1) {
                            size += n;
                            if (size > 256L * 1024 * 1024) throw new IOException("Inspection limit is 256 MiB");
                            stdin.write(buf, 0, n);
                        }
                    }
                }
            }
            String report;
            try (InputStream out = p.getInputStream()) {
                report = readReport(out);
            }
            int exit = p.waitFor();
            if (exit != 0) {
                try (InputStream log = new FileInputStream(errors)) {
                    throw new IOException("exit " + exit + "\n" + readReport(log));
                }
            }
            return (box.isFile() ? "Bionic Box64" : "Android x86-64") + "\n\n" + report;
        } finally {
            Process p = child;
            if (p != null) p.destroyForcibly();
            child = null;
            errors.delete();
        }
    }

    private static String readReport(InputStream stream) throws IOException {
        byte[] bytes = new byte[4096];
        int used = 0;
        while (used < bytes.length) {
            int count = stream.read(bytes, used, bytes.length - used);
            if (count == -1) break;
            used += count;
        }
        return new String(bytes, 0, used, StandardCharsets.UTF_8).trim();
    }

    @Override protected void onDestroy() {
        worker.shutdownNow();
        Process p = child;
        if (p != null) p.destroyForcibly();
        super.onDestroy();
    }
}
