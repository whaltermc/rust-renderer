package dev.rustrenderer.plugin;

import android.app.Activity;
import android.os.Bundle;
import android.widget.TextView;
import android.widget.LinearLayout;
import android.widget.Button;
import android.view.Gravity;
import android.content.Intent;
import android.net.Uri;

public class MainActivity extends Activity {
    @Override
    protected void onCreate(Bundle b) {
        super.onCreate(b);
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(48, 96, 48, 48);
        root.setGravity(Gravity.TOP);

        TextView title = new TextView(this);
        title.setTextSize(22);
        title.setText("RustGL — desktop OpenGL 4.0 on wgpu");
        root.addView(title);

        TextView info = new TextView(this);
        info.setText("\nDesktop OpenGL 4.0 on wgpu.\n"
            + "\nRenderer options (set in ZalithLauncher renderer settings):\n"
            + "RUSTGL_BACKEND=vulkan|gles (default: both)\n"
            + "RENDERER_DEBUG=1\n");
        root.addView(info);

        Button docs = new Button(this);
        docs.setText("Open docs");
        docs.setOnClickListener(v -> {
            Intent i = new Intent(Intent.ACTION_VIEW, Uri.parse("https://github.com/WhalterMC/rust-renderer"));
            startActivity(i);
        });
        root.addView(docs);

        setContentView(root);
    }
}
