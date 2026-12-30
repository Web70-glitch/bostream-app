package app.bostream;

import android.app.NativeActivity;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageInstaller;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Process;
import android.provider.Settings;
import android.view.HapticFeedbackConstants;
import android.widget.Toast;

import androidx.core.content.ContextCompat;
import androidx.core.content.pm.PackageInfoCompat;

import org.json.JSONException;
import org.json.JSONObject;

import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;

/**
 * La fenêtre de l'application : tout le reste se passe en Rust. Ne restent ici que les gestes que seul
 * Android sait faire (ouvrir le lecteur, partager, installer une mise à jour).
 */
public class MainActivity extends NativeActivity {
    static {
        System.loadLibrary("bostream");
    }

    private static final String RESULT = "app.bostream.INSTALL";
    private boolean registered;

    private native void nativeBack();

    private native void nativeResume();

    @Override
    protected void onResume() {
        super.onResume();
        // L'autorisation vient d'être donnée : l'installation reprend sans rien redemander.
        if (waiting != null) {
            String path = waiting;
            waiting = null;
            if (getPackageManager().canRequestPackageInstalls()) install(path);
        }
        nativeResume();
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        // La navigation est tenue par le Rust ; à la racine, il range l'application.
        nativeBack();
    }

    @Override
    protected void onDestroy() {
        if (registered) unregisterReceiver(receiver);
        boolean leaving = isFinishing();
        super.onDestroy();
        // Une application native fermée repart de zéro la prochaine fois.
        if (leaving) Process.killProcess(Process.myPid());
    }

    /* ---------- Appelés depuis le Rust ---------- */

    /** « 42\nTitre » : un téléchargement avance ; vide : plus rien en cours. */
    public void keeping(String state) {
        runOnUiThread(() -> DownloadService.show(getApplicationContext(), state));
    }

    public void askNotify() {
        if (Build.VERSION.SDK_INT >= 33) runOnUiThread(() -> {
            if (checkSelfPermission("android.permission.POST_NOTIFICATIONS") != android.content.pm.PackageManager.PERMISSION_GRANTED)
                requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, 2);
        });
    }

    public long freeSpace() {
        return getFilesDir().getUsableSpace();
    }

    public String config() {
        JSONObject o = new JSONObject();
        try {
            android.content.pm.PackageInfo info = getPackageManager().getPackageInfo(getPackageName(), 0);
            o.put("home", getString(R.string.home))
                    .put("files", getFilesDir().getAbsolutePath())
                    .put("cache", getCacheDir().getAbsolutePath())
                    .put("code", PackageInfoCompat.getLongVersionCode(info))
                    .put("name", info.versionName);
            String demo = BuildConfig.DEBUG ? getIntent().getStringExtra("demo") : null;
            if (demo != null) o.put("demo", demo);
        } catch (Exception e) {
            // Les valeurs manquantes prennent leur défaut côté Rust.
        }
        return o.toString();
    }

    /** Le petit coup sec sous le doigt (respecte le réglage « retour tactile » du téléphone). */
    public void haptic() {
        runOnUiThread(() -> getWindow().getDecorView().performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP));
    }

    public void openPlayer() {
        runOnUiThread(() -> startActivity(new Intent(this, PlayerActivity.class)));
    }

    public void toBack() {
        runOnUiThread(() -> moveTaskToBack(true));
    }

    public void share(String text) {
        runOnUiThread(() -> startActivity(Intent.createChooser(
                new Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text), "Inviter")));
    }

    public void openUrl(String address) {
        Uri uri = Uri.parse(address);
        if (!"https".equals(uri.getScheme()) && !"http".equals(uri.getScheme())) return;
        runOnUiThread(() -> {
            try {
                startActivity(new Intent(Intent.ACTION_VIEW, uri));
            } catch (Exception e) {
                Toast.makeText(this, "Aucun navigateur sur ce téléphone.", Toast.LENGTH_LONG).show();
            }
        });
    }

    private String waiting;

    /** Le fichier a déjà été vérifié (empreinte) ; Android vérifie en plus la signature. */
    public void install(String path) {
        runOnUiThread(() -> {
            if (!getPackageManager().canRequestPackageInstalls()) {
                Toast.makeText(this, "Autorise Bostream à installer ses mises à jour, puis reviens.", Toast.LENGTH_LONG).show();
                waiting = path;
                startActivity(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + getPackageName())));
                return;
            }
            if (!registered) {
                registered = true;
                ContextCompat.registerReceiver(this, receiver, new IntentFilter(RESULT), ContextCompat.RECEIVER_NOT_EXPORTED);
            }
            new Thread(() -> commit(new File(path))).start();
        });
    }

    private void commit(File apk) {
        PackageInstaller installer = getPackageManager().getPackageInstaller();
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setAppPackageName(getPackageName());
        try {
            int id = installer.createSession(params);
            try (PackageInstaller.Session session = installer.openSession(id)) {
                try (InputStream in = new FileInputStream(apk); OutputStream out = session.openWrite("bostream.apk", 0, apk.length())) {
                    byte[] buffer = new byte[64 * 1024];
                    for (int n; (n = in.read(buffer)) != -1; ) out.write(buffer, 0, n);
                    session.fsync(out);
                }
                Intent result = new Intent(RESULT).setPackage(getPackageName());
                int flags = PendingIntent.FLAG_UPDATE_CURRENT
                        | (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S ? PendingIntent.FLAG_MUTABLE : 0);
                session.commit(PendingIntent.getBroadcast(this, id, result, flags).getIntentSender());
            }
        } catch (IOException | SecurityException e) {
            runOnUiThread(() -> Toast.makeText(this, "La mise à jour a échoué.", Toast.LENGTH_LONG).show());
        }
    }

    private final BroadcastReceiver receiver = new BroadcastReceiver() {
        @Override
        @SuppressWarnings("deprecation")
        public void onReceive(Context context, Intent intent) {
            int status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
            if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
                Intent confirm = intent.getParcelableExtra(Intent.EXTRA_INTENT);
                if (confirm != null) startActivity(confirm);
            } else if (status != PackageInstaller.STATUS_SUCCESS) {
                Toast.makeText(context, "Mise à jour annulée ou refusée par Android.", Toast.LENGTH_LONG).show();
            }
        }
    };
}
