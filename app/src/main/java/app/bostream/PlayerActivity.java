package app.bostream;

import android.widget.Toast;
import android.view.SurfaceView;
import android.view.SurfaceHolder;
import android.view.Surface;
import android.os.PowerManager;
import android.os.Build;
import android.content.pm.ApplicationInfo;
import android.animation.ValueAnimator;
import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.media.AudioManager;
import android.net.Uri;
import android.provider.Settings;
import android.view.HapticFeedbackConstants;
import android.view.KeyEvent;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.view.animation.DecelerateInterpolator;
import android.view.animation.OvershootInterpolator;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.text.TextUtils;
import android.view.GestureDetector;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.ScrollView;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.core.view.WindowCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.core.view.WindowInsetsControllerCompat;
import androidx.media3.common.AudioAttributes;
import androidx.media3.common.C;
import androidx.media3.common.Format;
import androidx.media3.exoplayer.DecoderReuseEvaluation;
import androidx.media3.common.MediaItem;
import androidx.media3.common.MimeTypes;
import androidx.media3.common.PlaybackException;
import androidx.media3.common.PlaybackParameters;
import androidx.media3.common.Player;
import androidx.media3.common.TrackSelectionOverride;
import androidx.media3.common.TrackSelectionParameters;
import androidx.media3.common.Tracks;
import androidx.media3.common.VideoSize;
import androidx.media3.common.util.UnstableApi;
import androidx.media3.datasource.DefaultDataSource;
import androidx.media3.datasource.okhttp.OkHttpDataSource;
import androidx.media3.exoplayer.DefaultRenderersFactory;
import androidx.media3.exoplayer.ExoPlaybackException;
import androidx.media3.exoplayer.ExoPlayer;
import androidx.media3.exoplayer.analytics.AnalyticsListener;
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory;
import androidx.media3.ui.AspectRatioFrameLayout;
import androidx.media3.ui.PlayerView;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

import okhttp3.HttpUrl;
import okhttp3.OkHttpClient;
import okhttp3.Request;

/**
 * L'écran de lecture : ExoPlayer et des commandes aux couleurs du site. Il ne décide rien — il envoie son
 * état et les touches au Rust, puis fait ce que le Rust répond.
 */
@UnstableApi
public class PlayerActivity extends Activity {
    static {
        System.loadLibrary("bostream");
    }

    private native String nativePlayer(String event);

    private static final int INK = 0xFF0B0C14, IVORY = 0xFFF4F0E8, AMBER = 0xFFF5B942, PERI = 0xFF8C99FF;
    private static final long TICK_MS = 200, HIDE_MS = 3500, PAUSE_SCREEN_MS = 4500;

    private final Handler handler = new Handler(Looper.getMainLooper());
    private final OkHttpClient http = new OkHttpClient();
    private Typeface body, strong, display;
    private float dp;

    private ExoPlayer player;
    private PlayerView video;
    private Look look;
    private boolean loaded, softwareDecoder, stopped, closed;
    private int wantedAudio = -1, wantedImageSub = -1;
    private String wantedAudioLang = "";

    private FrameLayout root, controls, pauseScreen, panel, hud, unlock;
    private View errorQuality;
    private LinearLayout panelBody, sheet, errorBox, chatBar, head, foot, center, hudBox;
    private TextView title, subtitle, badge, clockNow, clockLeft, cue, notice, busyText, errorText, pauseTitle, pauseSub, pauseMeta, pauseText, panelTitle;
    private TextView tracksButton, qualityButton, speedButton, nextButton, skipButton, chatButton, peek;
    private TextView backStep, aheadStep, hudText;
    private ImageView playIcon, pauseLogo, zoomButton, hudIcon;
    private View back10, ahead10, ripple;
    private ProgressBar spinner, hudLevel;
    private Bar bar;
    private EditText chatInput;
    private LinearLayout pauseWords;

    private double position, duration;
    private boolean playing = true, live, inParty;
    /** Le salon est arrêté pour quelqu'un qui charge : un simple toucher ne doit pas repartir sans lui. */
    private boolean hold;
    private long touchedAt, pausedSince;
    private String skipText = "", nextText = "";
    private boolean more;
    private boolean locked;

    /* ---------- Cycle de vie ---------- */

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        dp = getResources().getDisplayMetrics().density;
        look = new Look(this);
        openSession();
        body = font("fonts/manrope.ttf", 500);
        strong = font("fonts/manrope.ttf", 800);
        display = font("fonts/fraunces.ttf", 650);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        build();
        immersive();
        touched();
        handler.post(tick);
    }

    private Typeface font(String asset, int weight) {
        try {
            return new Typeface.Builder(getAssets(), asset).setFontVariationSettings("'wght' " + weight).setWeight(weight).build();
        } catch (RuntimeException e) {
            return Typeface.DEFAULT;
        }
    }

    private void immersive() {
        WindowCompat.setDecorFitsSystemWindows(getWindow(), false);
        WindowInsetsControllerCompat c = WindowCompat.getInsetsController(getWindow(), getWindow().getDecorView());
        c.hide(WindowInsetsCompat.Type.systemBars());
        c.setSystemBarsBehavior(WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
    }

    @Override
    public void onWindowFocusChanged(boolean focus) {
        super.onWindowFocusChanged(focus);
        if (focus) immersive();
    }

    @Override
    protected void onStart() {
        super.onStart();
        if (session != null) session.setActive(true);
        if (stopped) {
            stopped = false;
            if (player != null && loaded && !live) player.prepare();
            send("foreground");
            handler.removeCallbacks(tick);
            handler.post(tick);
        }
    }

    /** Casque, clavier ou télécommande : les touches de lecture pilotent le film. */
    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        int key = event.getKeyCode();
        boolean both = key == KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE || key == KeyEvent.KEYCODE_HEADSETHOOK;
        boolean play = key == KeyEvent.KEYCODE_MEDIA_PLAY, pause = key == KeyEvent.KEYCODE_MEDIA_PAUSE;
        int side = key == KeyEvent.KEYCODE_MEDIA_FAST_FORWARD ? 1 : key == KeyEvent.KEYCODE_MEDIA_REWIND ? -1 : 0;
        if (!both && !play && !pause && side == 0) return super.dispatchKeyEvent(event);
        if (event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
            if (both) send("toggle");
            else if (side != 0) jump(side);
            else wish(play);
        }
        return true;
    }

    private void wish(boolean play) {
        if (play != playing) send("toggle");
    }

    private void jump(int side) {
        if (!live) send("jump", "v", side * look.step());
    }

    /** Les boutons d'un casque Bluetooth passent par la session multimédia d'Android, pas par la fenêtre. */
    private MediaSession session;

    private void openSession() {
        session = new MediaSession(this, "bostream");
        session.setCallback(new MediaSession.Callback() {
            @Override public void onPlay() { wish(true); }
            @Override public void onPause() { wish(false); }
            @Override public void onFastForward() { jump(1); }
            @Override public void onRewind() { jump(-1); }
        }, handler);
        tellSession();
    }

    /** Android choisit entre « lecture » et « pause » d'après ce qu'on lui annonce ici. */
    private void tellSession() {
        if (session == null) return;
        long actions = PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE | PlaybackState.ACTION_PLAY_PAUSE
                | PlaybackState.ACTION_FAST_FORWARD | PlaybackState.ACTION_REWIND;
        session.setPlaybackState(new PlaybackState.Builder().setActions(actions)
                .setState(playing ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED,
                        PlaybackState.PLAYBACK_POSITION_UNKNOWN, playing ? 1f : 0f)
                .build());
    }

    @Override
    protected void onStop() {
        super.onStop();
        if (session != null) session.setActive(false);
        stopped = true;
        handler.removeCallbacks(tick);
        send("background");
        if (player != null) {
            player.pause();
            // Libère les décodeurs en gardant la position.
            player.stop();
        }
    }

    @Override
    protected void onDestroy() {
        handler.removeCallbacksAndMessages(null);
        if (session != null) session.release();
        session = null;
        if (!closed && isFinishing()) {
            closed = true;
            nativePlayer("{\"e\":\"close\"}");
        }
        release();
        super.onDestroy();
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (locked) {
            showUnlock();
        } else if (panel.getVisibility() == View.VISIBLE) {
            closePanel();
        } else if (chatBar.getVisibility() == View.VISIBLE) {
            chatBar.setVisibility(View.GONE);
            touched();
        } else {
            finish();
        }
    }

    /* ---------- Dialogue avec le Rust ---------- */

    private final Runnable tick = new Runnable() {
        @Override
        public void run() {
            JSONObject o = new JSONObject();
            try {
                if (smooth != null && tooHot()) {
                    fluidRefused = "Images fluides coupées : le téléphone chauffe.";
                    Toast.makeText(PlayerActivity.this, fluidRefused, Toast.LENGTH_LONG).show();
                    applyFluid();
                }
                o.put("e", "tick").put("loaded", loaded);
                if (player != null && loaded) {
                    int state = player.getPlaybackState();
                    long d = player.getDuration();
                    o.put("t", Math.max(0, player.getCurrentPosition()) / 1000.0)
                            .put("d", d == C.TIME_UNSET || d < 0 ? 0 : d / 1000.0)
                            .put("playing", player.getPlayWhenReady())
                            .put("buffering", state == Player.STATE_BUFFERING)
                            .put("ready", state == Player.STATE_READY)
                            .put("ended", state == Player.STATE_ENDED);
                }
            } catch (JSONException ignored) {
                return;
            }
            apply(nativePlayer(o.toString()));
            refreshOverlay();
            if (!closed && !stopped) handler.postDelayed(this, TICK_MS);
        }
    };

    private void send(String event) {
        send(event, null, null);
    }

    private void send(String event, String key, Object value) {
        JSONObject o = new JSONObject();
        try {
            o.put("e", event);
            if (key != null) o.put(key, value);
        } catch (JSONException ignored) {
            return;
        }
        apply(nativePlayer(o.toString()));
    }

    private void apply(String text) {
        if (closed || text == null) return;
        try {
            JSONObject o = new JSONObject(text);
            if (o.optBoolean("close")) {
                closed = true;
                finish();
                return;
            }
            JSONObject load = o.optJSONObject("load");
            if (load != null) open(load);
            JSONArray commands = o.optJSONArray("commands");
            if (commands != null) for (int i = 0; i < commands.length(); i++) command(commands.getJSONObject(i));
            JSONObject view = o.optJSONObject("view");
            if (view != null) render(view);
            JSONObject sheet = o.optJSONObject("panel");
            if (sheet != null) showPanel(sheet);
        } catch (JSONException ignored) {
            // Une réponse illisible est simplement ignorée, le battement suivant corrige.
        }
    }

    private void command(JSONObject c) {
        if (player == null) return;
        switch (c.optString("c")) {
            case "play":
                if (!stopped) {
                    if (player.getPlaybackState() == Player.STATE_IDLE) player.prepare();
                    player.play();
                }
                break;
            case "pause":
                player.pause();
                break;
            case "seek":
                player.seekTo((long) (c.optDouble("t", 0) * 1000));
                break;
            case "rate":
                player.setPlaybackParameters(new PlaybackParameters((float) c.optDouble("v", 1)));
                break;
            case "audio":
                wantedAudio = c.optInt("i", -1);
                wantedAudioLang = c.optString("lang");
                applyTracks();
                break;
            case "imageSub":
                wantedImageSub = c.optInt("i", -1);
                applyTracks();
                break;
            case "stop":
                loaded = false;
                player.stop();
                player.clearMediaItems();
                break;
            default:
                break;
        }
    }

    private void open(JSONObject load) throws JSONException {
        String url = load.getString("url");
        if (!url.startsWith("file:") && HttpUrl.parse(url) == null) return;
        if (player == null) create();
        live = load.optBoolean("live");
        softwareDecoder = false;
        wantedAudio = load.optInt("audio", -1);
        wantedAudioLang = load.optString("audioLang");
        wantedImageSub = load.optInt("imageSub", -1);
        player.setTrackSelectionParameters(player.getTrackSelectionParameters().buildUpon()
                .clearOverridesOfType(C.TRACK_TYPE_AUDIO)
                .clearOverridesOfType(C.TRACK_TYPE_TEXT)
                .setPreferredAudioLanguage(wantedAudioLang.isEmpty() ? "fr" : wantedAudioLang)
                // Les sous-titres texte sont dessinés par nous.
                .setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true)
                .build());
        // Le cookie de session ne part que vers le serveur Bostream, jamais vers une adresse de renvoi.
        final String cookie = load.optString("cookie"), host = load.optString("cookieHost");
        OkHttpClient client = http.newBuilder().addNetworkInterceptor(chain -> {
            Request r = chain.request();
            HttpUrl u = r.url();
            String authority = u.port() == HttpUrl.defaultPort(u.scheme()) ? u.host() : u.host() + ":" + u.port();
            Request.Builder b = r.newBuilder().removeHeader("Cookie");
            if (!cookie.isEmpty() && authority.equalsIgnoreCase(host)) b.header("Cookie", "vs=" + cookie);
            return chain.proceed(b.build());
        }).build();
        OkHttpDataSource.Factory web = new OkHttpDataSource.Factory(client).setUserAgent(load.optString("agent", "Bostream"));
        DefaultDataSource.Factory data = new DefaultDataSource.Factory(this, web);
        MediaItem.Builder item = new MediaItem.Builder().setUri(Uri.parse(url));
        if (load.optBoolean("hls")) item.setMimeType(MimeTypes.APPLICATION_M3U8);
        long startMs = (long) (load.optDouble("start", 0) * 1000);
        player.setMediaSource(new DefaultMediaSourceFactory(data).createMediaSource(item.build()), live ? C.TIME_UNSET : startMs);
        player.prepare();
        player.setPlayWhenReady(load.optBoolean("play", true) && !stopped);
        loaded = true;

        JSONObject info = load.optJSONObject("info");
        if (info != null) {
            title.setText(info.optString("title"));
            pauseTitle.setText(info.optString("title"));
            set(pauseSub, info.optString("subtitle"));
            pauseMeta.setText(info.optString("meta"));
            pauseText.setText(info.optString("overview"));
            String logo = info.optString("logo");
            android.graphics.Bitmap art = logo.isEmpty() ? null : BitmapFactory.decodeFile(logo);
            pauseLogo.setImageBitmap(art);
            pauseLogo.setVisibility(art == null ? View.GONE : View.VISIBLE);
            pauseTitle.setVisibility(art == null ? View.VISIBLE : View.GONE);
        }
    }

    private void create() {
        DefaultRenderersFactory renderers = new DefaultRenderersFactory(this)
                // Le décodeur FFmpeg ne sert que si le téléphone ne sait pas lire la piste audio.
                .setExtensionRendererMode(DefaultRenderersFactory.EXTENSION_RENDERER_MODE_ON)
                .setEnableDecoderFallback(true);
        player = new ExoPlayer.Builder(this, renderers).build();
        player.setAudioAttributes(new AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MOVIE).build(), true);
        player.setHandleAudioBecomingNoisy(true);
        player.addListener(listener);
        player.addAnalyticsListener(new AnalyticsListener() {
            @Override
            public void onVideoDecoderInitialized(@NonNull EventTime time, @NonNull String name, long initialized, long took) {
                softwareDecoder = name.startsWith("c2.android.") || name.startsWith("OMX.google.");
            }

            @Override
            public void onVideoInputFormatChanged(@NonNull EventTime time, @NonNull Format format, DecoderReuseEvaluation reuse) {
                // Le format n'est pas toujours connu quand les pistes sont annoncées : on revérifie (HDR).
                handler.post(PlayerActivity.this::applyFluid);
            }

            @Override
            public void onAudioDecoderInitialized(@NonNull EventTime time, @NonNull String name, long initialized, long took) {
                // Dans le journal du téléphone : quel décodeur lit le son (utile si un film reste muet).
                android.util.Log.i("bostream", "son : " + name);
            }
        });
        video.setPlayer(player);
        wire();
    }

    private void release() {
        if (player == null) return;
        video.setPlayer(null);
        player.release();
        player = null;
        loaded = false;
    }

    private final Player.Listener listener = new Player.Listener() {
        @Override
        public void onVideoSizeChanged(@NonNull VideoSize size) {
            if (smooth != null) smooth.video(Math.round(size.width * size.pixelWidthHeightRatio), size.height);
            placeImageSubs();
            // De la 4K décodée sans le matériel ne donne qu'une image saccadée.
            if (softwareDecoder && (size.width > 2560 || size.height > 1440)) later("video");
        }

        @Override
        public void onTracksChanged(@NonNull Tracks tracks) {
            if (tracks.containsType(C.TRACK_TYPE_VIDEO) && !tracks.isTypeSupported(C.TRACK_TYPE_VIDEO, true)) later("video");
            else if (tracks.containsType(C.TRACK_TYPE_AUDIO) && !tracks.isTypeSupported(C.TRACK_TYPE_AUDIO, true)) later("audio");
            else handler.post(PlayerActivity.this::applyTracks);
            handler.post(PlayerActivity.this::applyFluid);
        }

        @Override
        public void onPlayerError(@NonNull PlaybackException error) {
            String kind = "network";
            if (error instanceof ExoPlaybackException) {
                ExoPlaybackException e = (ExoPlaybackException) error;
                boolean decoding = error.errorCode >= 3000 && error.errorCode < 6000;
                if (decoding && e.type == ExoPlaybackException.TYPE_RENDERER && e.rendererFormat != null)
                    kind = MimeTypes.isAudio(e.rendererFormat.sampleMimeType) ? "audio" : "video";
                else if (decoding) kind = "video";
            }
            later(kind);
        }

        private void later(String kind) {
            handler.post(() -> {
                loaded = false;
                send("error", "kind", kind);
            });
        }
    };

    /* ---------- Pistes ---------- */

    private List<Tracks.Group> groups(int type) {
        List<Tracks.Group> out = new ArrayList<>();
        for (Tracks.Group g : player.getCurrentTracks().getGroups()) if (g.getType() == type) out.add(g);
        return out;
    }

    private static boolean isImage(Format f) {
        String all = (f.sampleMimeType + " " + f.codecs).toLowerCase(Locale.ROOT);
        return all.contains("pgs") || all.contains("vobsub") || all.contains("dvbsub");
    }

    private static String iso(String lang) {
        return lang == null || lang.isEmpty() ? "" : Locale.forLanguageTag(lang).getDisplayLanguage(Locale.ENGLISH);
    }

    private void applyTracks() {
        if (player == null || player.getCurrentTracks().isEmpty()) return;
        TrackSelectionParameters.Builder b = player.getTrackSelectionParameters().buildUpon();
        boolean changed = false;
        if (wantedAudio >= 0) {
            List<Tracks.Group> audio = groups(C.TRACK_TYPE_AUDIO);
            Tracks.Group pick = wantedAudio < audio.size() ? audio.get(wantedAudio) : null;
            // Les numéros ne correspondent pas toujours d'un lecteur à l'autre : la langue départage.
            String want = iso(wantedAudioLang);
            if (!want.isEmpty() && (pick == null || !want.equals(iso(pick.getTrackFormat(0).language)))) {
                for (Tracks.Group g : audio) {
                    if (want.equals(iso(g.getTrackFormat(0).language))) {
                        pick = g;
                        break;
                    }
                }
            }
            if (pick != null && !pick.isSelected()) {
                b.clearOverridesOfType(C.TRACK_TYPE_AUDIO).addOverride(new TrackSelectionOverride(pick.getMediaTrackGroup(), 0));
                changed = true;
            }
        }
        Tracks.Group sub = null;
        if (wantedImageSub >= 0) {
            int n = 0;
            for (Tracks.Group g : groups(C.TRACK_TYPE_TEXT)) {
                if (isImage(g.getTrackFormat(0)) && n++ == wantedImageSub) {
                    sub = g;
                    break;
                }
            }
        }
        boolean off = player.getTrackSelectionParameters().disabledTrackTypes.contains(C.TRACK_TYPE_TEXT);
        if (sub != null && (off || !sub.isSelected())) {
            b.setTrackTypeDisabled(C.TRACK_TYPE_TEXT, false).clearOverridesOfType(C.TRACK_TYPE_TEXT)
                    .addOverride(new TrackSelectionOverride(sub.getMediaTrackGroup(), 0));
            changed = true;
        } else if (sub == null && !off) {
            b.setTrackTypeDisabled(C.TRACK_TYPE_TEXT, true).clearOverridesOfType(C.TRACK_TYPE_TEXT);
            changed = true;
        }
        if (changed) player.setTrackSelectionParameters(b.build());
    }

    /* ---------- Affichage ---------- */

    private void render(JSONObject v) {
        position = v.optDouble("position", 0);
        duration = v.optDouble("duration", 0);
        live = v.optBoolean("live");
        hold = v.optBoolean("hold");
        boolean now = v.optBoolean("playing", true);
        if (now != playing) {
            playing = now;
            pausedSince = now ? 0 : System.currentTimeMillis();
            swapPlayIcon();
            tellSession();
        }
        subtitle.setText(v.optString("subtitle"));
        set(badge, v.optString("party"));
        inParty = !v.optString("party").isEmpty();
        set(notice, v.optString("notice"));
        set(cue, v.optString("cue"));
        String busy = v.optString("busy"), error = v.optString("error");
        boolean waiting = !busy.isEmpty() || (player != null && loaded && player.getPlaybackState() == Player.STATE_BUFFERING);
        spinner.setVisibility(waiting && error.isEmpty() ? View.VISIBLE : View.GONE);
        set(busyText, error.isEmpty() ? busy : "");
        // La roue de chargement prend la place des boutons du milieu.
        center.setVisibility(waiting || !error.isEmpty() ? View.INVISIBLE : View.VISIBLE);
        errorBox.setVisibility(error.isEmpty() ? View.GONE : View.VISIBLE);
        errorText.setText(error);
        skipText = v.optString("skip");
        nextText = v.optString("next");
        more = v.optBoolean("more");
        clockNow.setText(live ? "En direct" : v.optString("now"));
        clockLeft.setText(live ? "" : v.optString("left"));
        bar.setVisibility(live ? View.INVISIBLE : View.VISIBLE);
        if (!bar.dragging) bar.set(duration > 0 ? (float) (position / duration) : 0);
        back10.setVisibility(live ? View.INVISIBLE : View.VISIBLE);
        ahead10.setVisibility(live ? View.INVISIBLE : View.VISIBLE);
        tracksButton.setVisibility(live ? View.GONE : View.VISIBLE);
        qualityButton.setVisibility(live || v.optBoolean("offline") ? View.GONE : View.VISIBLE);
        errorQuality.setVisibility(v.optBoolean("offline") ? View.GONE : View.VISIBLE);
        speedButton.setVisibility(live || inParty ? View.GONE : View.VISIBLE);
        nextButton.setVisibility(more && nextText.isEmpty() ? View.VISIBLE : View.GONE);
        chatButton.setVisibility(inParty ? View.VISIBLE : View.GONE);
        applySpeed();
    }

    /** La vitesse choisie ne vaut que seul : en salon tout le monde avance ensemble, en direct il n'y a rien à rattraper. */
    private void applySpeed() {
        if (player == null || inParty || boosting) return;
        float wanted = live ? 1f : look.speed();
        if (Math.abs(player.getPlaybackParameters().speed - wanted) > 0.01f) player.setPlaybackParameters(new PlaybackParameters(wanted));
    }

    private void swapPlayIcon() {
        playIcon.animate().cancel();
        playIcon.animate().scaleX(0.4f).scaleY(0.4f).rotation(playing ? -40 : 40).setDuration(90).withEndAction(() -> {
            playIcon.setImageResource(playing ? R.drawable.i_pause : R.drawable.i_play);
            playIcon.setRotation(playing ? 40 : -40);
            playIcon.animate().scaleX(1).scaleY(1).rotation(0).setDuration(240).setInterpolator(new OvershootInterpolator(2f)).start();
        }).start();
    }

    private static void set(TextView view, String text) {
        if (!TextUtils.equals(view.getText(), text)) view.setText(text);
        view.setVisibility(text.isEmpty() ? View.GONE : View.VISIBLE);
    }

    private void touched() {
        touchedAt = System.currentTimeMillis();
        if (!playing) pausedSince = touchedAt;
    }

    private boolean panelOpen() {
        return panel.getVisibility() == View.VISIBLE;
    }

    /** Montre ou cache commandes, écran de pause et boutons volants. */
    private void refreshOverlay() {
        long now = System.currentTimeMillis();
        boolean busy = panelOpen() || chatBar.getVisibility() == View.VISIBLE || bar.dragging;
        boolean pauseView = !locked && !playing && !busy && !live && loaded && errorBox.getVisibility() != View.VISIBLE
                && spinner.getVisibility() != View.VISIBLE && !hold && pausedSince > 0 && now - pausedSince > PAUSE_SCREEN_MS;
        showPause(pauseView);
        boolean show = !locked && !pauseView && (busy || now - touchedAt < HIDE_MS || !playing) && !panelOpen() && !scrubbing;
        showControls(show);
        String floating = skipText.isEmpty() ? nextText : skipText;
        if (!floating.isEmpty()) skipButton.setText(floating);
        fade(skipButton, !floating.isEmpty() && !pauseView && !panelOpen() && !locked, 220);
        // Les sous-titres remontent quand les commandes sont là.
        float lift = show ? -(look.get("place", 0) == 1 ? 62 : 106) * dp : 0;
        if (cue.getTag() == null || (Float) cue.getTag() != lift) {
            cue.setTag(lift);
            cue.animate().translationY(lift).setDuration(220).start();
        }
    }

    private void showControls(boolean on) {
        Object wanted = controls.getTag();
        if (wanted != null && (Boolean) wanted == on) return;
        controls.setTag(on);
        controls.animate().cancel();
        DecelerateInterpolator slow = new DecelerateInterpolator(2f);
        if (on) {
            if (controls.getVisibility() != View.VISIBLE) {
                controls.setAlpha(0);
                head.setTranslationY(-26 * dp);
                foot.setTranslationY(40 * dp);
                center.setScaleX(0.78f);
                center.setScaleY(0.78f);
                controls.setVisibility(View.VISIBLE);
            }
            controls.animate().alpha(1).setDuration(200).withEndAction(null).start();
            head.animate().translationY(0).setDuration(320).setInterpolator(slow).start();
            foot.animate().translationY(0).setDuration(320).setInterpolator(slow).start();
            center.animate().scaleX(1).scaleY(1).setDuration(360).setInterpolator(new OvershootInterpolator(1.6f)).start();
        } else if (controls.getVisibility() == View.VISIBLE) {
            controls.animate().alpha(0).setDuration(200).withEndAction(() -> controls.setVisibility(View.INVISIBLE)).start();
            head.animate().translationY(-18 * dp).setDuration(200).start();
            foot.animate().translationY(28 * dp).setDuration(200).start();
            center.animate().scaleX(0.86f).scaleY(0.86f).setDuration(200).start();
        }
    }

    private void showPause(boolean on) {
        boolean was = pauseScreen.getTag() != null && (Boolean) pauseScreen.getTag();
        if (on && !was) {
            // Les mots arrivent un à un, depuis la gauche.
            for (int i = 0; i < pauseWords.getChildCount(); i++) {
                View child = pauseWords.getChildAt(i);
                child.setAlpha(0);
                child.setTranslationX(-36 * dp);
                child.animate().alpha(1).translationX(0).setStartDelay(120 + i * 70L).setDuration(420)
                        .setInterpolator(new DecelerateInterpolator(2f)).start();
            }
        }
        fade(pauseScreen, on, 600);
    }

    private void fade(View v, boolean on, long ms) {
        Object wanted = v.getTag();
        if (wanted != null && (Boolean) wanted == on) return;
        v.setTag(on);
        v.animate().cancel();
        if (on) {
            if (v.getVisibility() != View.VISIBLE) {
                v.setAlpha(0);
                v.setVisibility(View.VISIBLE);
            }
            v.animate().alpha(1).setDuration(ms).withEndAction(null).start();
        } else if (v.getVisibility() == View.VISIBLE) {
            v.animate().alpha(0).setDuration(Math.min(ms, 220)).withEndAction(() -> v.setVisibility(View.INVISIBLE)).start();
        }
    }

    /* ---------- Briques ---------- */

    private int px(float v) {
        return Math.round(v * dp);
    }

    private TextView text(String value, float size, int color, Typeface face) {
        TextView t = new TextView(this);
        t.setText(value);
        t.setTextSize(size);
        t.setTextColor(color);
        t.setTypeface(face);
        t.setIncludeFontPadding(false);
        return t;
    }

    private static GradientDrawable round(int color, float radius) {
        GradientDrawable d = new GradientDrawable();
        d.setColor(color);
        d.setCornerRadius(radius);
        return d;
    }

    /** Un bouton qui s'enfonce sous le doigt et revient en rebondissant. */
    @SuppressLint("ClickableViewAccessibility")
    private void tap(View v, float radius, int color, Runnable action) {
        v.setBackground(new RippleDrawable(ColorStateList.valueOf(0x40FFFFFF), round(color, radius * dp), round(Color.WHITE, radius * dp)));
        v.setClickable(true);
        v.setOnTouchListener((x, e) -> {
            switch (e.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    x.animate().scaleX(0.88f).scaleY(0.88f).setDuration(80).start();
                    break;
                case MotionEvent.ACTION_UP:
                case MotionEvent.ACTION_CANCEL:
                    x.animate().scaleX(1).scaleY(1).setDuration(260).setInterpolator(new OvershootInterpolator(2.5f)).start();
                    break;
                default:
                    break;
            }
            return false;
        });
        v.setOnClickListener(x -> {
            x.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP);
            touched();
            action.run();
        });
    }

    private ImageView icon(int resource, int color, int pad) {
        ImageView i = new ImageView(this);
        i.setImageResource(resource);
        i.setImageTintList(ColorStateList.valueOf(color));
        i.setPadding(px(pad), px(pad), px(pad), px(pad));
        return i;
    }

    private void dress(TextView t, int icon, int color) {
        android.graphics.drawable.Drawable d = getDrawable(icon).mutate();
        d.setTint(color);
        d.setBounds(0, 0, px(17), px(17));
        t.setCompoundDrawables(d, null, null, null);
        t.setCompoundDrawablePadding(px(7));
    }

    private TextView pill(String label, int icon, Runnable action) {
        TextView t = text(label, 12.5f, IVORY, strong);
        t.setGravity(Gravity.CENTER_VERTICAL);
        t.setSingleLine();
        t.setPadding(px(13), px(10), px(15), px(10));
        if (icon != 0) dress(t, icon, IVORY);
        tap(t, 20, 0x21FFFFFF, action);
        return t;
    }

    private static FrameLayout.LayoutParams at(int w, int h, int gravity) {
        return new FrameLayout.LayoutParams(w, h, gravity);
    }

    private static final int FILL = ViewGroup.LayoutParams.MATCH_PARENT, WRAP = ViewGroup.LayoutParams.WRAP_CONTENT;

    private LinearLayout column() {
        LinearLayout l = new LinearLayout(this);
        l.setOrientation(LinearLayout.VERTICAL);
        return l;
    }

    private LinearLayout row() {
        LinearLayout l = new LinearLayout(this);
        l.setOrientation(LinearLayout.HORIZONTAL);
        l.setGravity(Gravity.CENTER_VERTICAL);
        return l;
    }

    private static LinearLayout.LayoutParams flex() {
        return new LinearLayout.LayoutParams(0, WRAP, 1);
    }

    private static LinearLayout.LayoutParams margin(int w, int h, int left, int top, int right, int bottom) {
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(w, h);
        p.setMargins(left, top, right, bottom);
        return p;
    }

    /* ---------- Construction de l'écran ---------- */

    private void build() {
        root = new FrameLayout(this);
        root.setBackgroundColor(Color.BLACK);
        video = (PlayerView) getLayoutInflater().inflate(R.layout.video, root, false);
        root.addView(video, at(FILL, FILL, Gravity.CENTER));

        ripple = new View(this);
        ripple.setVisibility(View.GONE);
        root.addView(ripple, at(px(420), px(420), Gravity.CENTER_VERTICAL | Gravity.START));
        buildGestures();

        buildPauseScreen();
        buildControls();

        cue = text("", 19, Color.WHITE, strong);
        cue.setGravity(Gravity.CENTER);
        cue.setLineSpacing(px(3), 1);
        cue.setVisibility(View.GONE);
        root.addView(cue, at(WRAP, WRAP, Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL));

        notice = text("", 13, IVORY, strong);
        notice.setPadding(px(18), px(11), px(18), px(11));
        notice.setBackground(round(0xE611131E, 22 * dp));
        notice.setVisibility(View.GONE);
        FrameLayout.LayoutParams noticeAt = at(WRAP, WRAP, Gravity.TOP | Gravity.CENTER_HORIZONTAL);
        noticeAt.topMargin = px(70);
        root.addView(notice, noticeAt);

        LinearLayout middle = column();
        middle.setGravity(Gravity.CENTER_HORIZONTAL);
        spinner = new ProgressBar(this);
        middle.addView(spinner, new LinearLayout.LayoutParams(px(58), px(58)));
        busyText = text("", 13, 0xCCF4F0E8, strong);
        busyText.setPadding(0, px(10), 0, 0);
        busyText.setGravity(Gravity.CENTER);
        busyText.setSingleLine();
        middle.addView(busyText, new LinearLayout.LayoutParams(px(320), WRAP));
        root.addView(middle, at(WRAP, WRAP, Gravity.CENTER));

        errorBox = column();
        errorBox.setGravity(Gravity.CENTER);
        errorBox.setPadding(px(28), px(22), px(28), px(22));
        errorBox.setBackground(round(0xF211131E, 22 * dp));
        errorText = text("", 14, IVORY, body);
        errorText.setGravity(Gravity.CENTER);
        errorBox.addView(errorText, new LinearLayout.LayoutParams(px(380), WRAP));
        LinearLayout choices = row();
        choices.setGravity(Gravity.CENTER);
        errorQuality = pill("Changer de qualité", R.drawable.i_gauge, () -> send("panel", "name", "quality"));
        choices.addView(errorQuality, margin(WRAP, WRAP, 0, 0, px(8), 0));
        choices.addView(pill("Quitter", R.drawable.i_close, this::finish));
        errorBox.addView(choices, margin(WRAP, WRAP, 0, px(16), 0, 0));
        errorBox.setVisibility(View.GONE);
        root.addView(errorBox, at(WRAP, WRAP, Gravity.CENTER));

        skipButton = text("", 14, INK, strong);
        skipButton.setPadding(px(22), px(13), px(22), px(13));
        tap(skipButton, 24, IVORY, () -> send(skipText.isEmpty() ? "next" : "skip"));
        skipButton.setVisibility(View.INVISIBLE);
        FrameLayout.LayoutParams skipAt = at(WRAP, WRAP, Gravity.BOTTOM | Gravity.END);
        skipAt.setMargins(0, 0, px(34), px(116));
        root.addView(skipButton, skipAt);

        buildHud();
        buildUnlock();
        buildChat();
        buildPanel();
        setContentView(root);
        // Le choix est gardé d'une vidéo à l'autre.
        setZoom(look.flag("zoom", false));
        dressUp();
    }

    /** Applique les goûts choisis : couleur, sous-titres, pas de saut. */
    private void dressUp() {
        int accent = look.accent();
        spinner.setIndeterminateTintList(ColorStateList.valueOf(accent));
        hudLevel.setProgressTintList(ColorStateList.valueOf(accent));
        tap(playIcon, 40, accent, () -> send("toggle"));
        bar.invalidate();
        zoomButton.setImageTintList(ColorStateList.valueOf(look.flag("zoom", false) ? accent : IVORY));
        backStep.setText(String.valueOf(look.step()));
        aheadStep.setText(String.valueOf(look.step()));
        int speed = Math.max(0, Math.min(Look.SPEEDS.length - 1, look.get("speed", 1)));
        speedButton.setText(Look.SPEED_NAMES[speed]);

        int color = look.get("color", 0);
        cue.setTextSize(look.subtitleSize());
        cue.setTextColor(color == 1 ? 0xFFFFE45C : color == 2 ? accent : Color.WHITE);
        int back = look.get("back", 0);
        if (back == 0) cue.setShadowLayer(6 * dp, 0, 1.5f * dp, Color.BLACK);
        else cue.setShadowLayer(0, 0, 0, 0);
        if (back == 1) {
            cue.setBackground(round(0xB3000000, 10 * dp));
            cue.setPadding(px(14), px(6), px(14), px(7));
        } else {
            cue.setBackground(null);
            cue.setPadding(0, 0, 0, 0);
        }
        FrameLayout.LayoutParams where = (FrameLayout.LayoutParams) cue.getLayoutParams();
        where.setMargins(px(48), 0, px(48), px(look.get("place", 0) == 1 ? 74 : 24));
        cue.setLayoutParams(where);
    }

    private void buildControls() {
        controls = new FrameLayout(this);
        View veil = new View(this);
        veil.setBackgroundColor(0x3805060A);
        controls.addView(veil, at(FILL, FILL, Gravity.CENTER));
        View top = new View(this);
        top.setBackground(new GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM, new int[]{0xD905060A, 0x0005060A}));
        controls.addView(top, at(FILL, px(120), Gravity.TOP));
        View bottom = new View(this);
        bottom.setBackground(new GradientDrawable(GradientDrawable.Orientation.BOTTOM_TOP, new int[]{0xEB05060A, 0x0005060A}));
        controls.addView(bottom, at(FILL, px(170), Gravity.BOTTOM));

        head = row();
        head.setPadding(px(18), px(14), px(18), 0);
        ImageView back = icon(R.drawable.i_left, IVORY, 12);
        tap(back, 23, 0x21FFFFFF, this::finish);
        head.addView(back, new LinearLayout.LayoutParams(px(46), px(46)));
        LinearLayout names = column();
        names.setPadding(px(14), 0, px(14), 0);
        title = text("", 19, IVORY, display);
        title.setSingleLine();
        title.setEllipsize(TextUtils.TruncateAt.END);
        names.addView(title);
        subtitle = text("", 12, 0xB3F4F0E8, body);
        subtitle.setSingleLine();
        subtitle.setEllipsize(TextUtils.TruncateAt.END);
        subtitle.setPadding(0, px(3), 0, 0);
        names.addView(subtitle);
        head.addView(names, flex());
        badge = text("", 12, INK, strong);
        badge.setPadding(px(12), px(7), px(12), px(7));
        badge.setBackground(round(PERI, 14 * dp));
        head.addView(badge);
        ImageView lock = icon(R.drawable.i_lock, IVORY, 13);
        tap(lock, 23, 0x21FFFFFF, () -> setLocked(true));
        head.addView(lock, margin(px(46), px(46), px(10), 0, 0, 0));
        // Remplir l'écran : on recadre l'image au lieu de laisser des bandes noires.
        zoomButton = icon(R.drawable.i_full, IVORY, 13);
        tap(zoomButton, 23, 0x21FFFFFF, () -> setZoom(!look.flag("zoom", false)));
        head.addView(zoomButton, margin(px(46), px(46), px(10), 0, 0, 0));
        ImageView gear = icon(R.drawable.i_gear, IVORY, 12);
        tap(gear, 23, 0x21FFFFFF, this::showLook);
        head.addView(gear, margin(px(46), px(46), px(10), 0, 0, 0));
        controls.addView(head, at(FILL, WRAP, Gravity.TOP));

        center = row();
        back10 = jump(true);
        center.addView(back10, margin(px(64), px(64), 0, 0, px(40), 0));
        playIcon = icon(R.drawable.i_pause, INK, 23);
        center.addView(playIcon, new LinearLayout.LayoutParams(px(80), px(80)));
        ahead10 = jump(false);
        center.addView(ahead10, margin(px(64), px(64), px(40), 0, 0, 0));
        controls.addView(center, at(WRAP, WRAP, Gravity.CENTER));

        foot = column();
        foot.setPadding(px(22), 0, px(22), px(14));
        LinearLayout line = row();
        clockNow = text("0:00", 12.5f, IVORY, strong);
        line.addView(clockNow);
        bar = new Bar(this);
        LinearLayout.LayoutParams barAt = new LinearLayout.LayoutParams(0, px(36), 1);
        barAt.setMargins(px(12), 0, px(12), 0);
        line.addView(bar, barAt);
        clockLeft = text("", 12.5f, 0xB3F4F0E8, strong);
        line.addView(clockLeft);
        foot.addView(line);
        LinearLayout actions = row();
        actions.setPadding(0, px(4), 0, 0);
        tracksButton = pill("Audio et sous-titres", R.drawable.i_subs, () -> send("panel", "name", "tracks"));
        actions.addView(tracksButton, margin(WRAP, WRAP, 0, 0, px(8), 0));
        qualityButton = pill("Qualité", R.drawable.i_gauge, () -> send("panel", "name", "quality"));
        actions.addView(qualityButton, margin(WRAP, WRAP, 0, 0, px(8), 0));
        speedButton = pill("1×", R.drawable.i_next, () -> {
            look.set("speed", (look.get("speed", 1) + 1) % Look.SPEEDS.length);
            dressUp();
            applySpeed();
        });
        actions.addView(speedButton, margin(WRAP, WRAP, 0, 0, px(8), 0));
        chatButton = pill("Salon", R.drawable.i_users, this::openChat);
        actions.addView(chatButton);
        // La cale a une hauteur fixe : une vue vide prendrait sinon tout l’écran.
        actions.addView(new View(this), new LinearLayout.LayoutParams(0, 1, 1));
        nextButton = pill("Épisode suivant", R.drawable.i_next, () -> send("next"));
        actions.addView(nextButton);
        foot.addView(actions);
        controls.addView(foot, at(FILL, WRAP, Gravity.BOTTOM));
        root.addView(controls, at(FILL, FILL, Gravity.CENTER));
    }

    private void setZoom(boolean on) {
        video.setResizeMode(on ? AspectRatioFrameLayout.RESIZE_MODE_ZOOM : AspectRatioFrameLayout.RESIZE_MODE_FIT);
        look.set("zoom", on);
        if (smooth != null) smooth.zoom(on);
        placeImageSubs();
        zoomButton.setImageTintList(ColorStateList.valueOf(on ? look.accent() : IVORY));
    }

    /** « −10 » et « +10 » : le nombre entre ses chevrons. */
    private View jump(boolean backwards) {
        FrameLayout box = new FrameLayout(this);
        ImageView arrow = icon(backwards ? R.drawable.i_left : R.drawable.i_right, 0x99F4F0E8, 0);
        FrameLayout.LayoutParams arrowAt = at(px(20), px(20), Gravity.CENTER_VERTICAL | (backwards ? Gravity.START : Gravity.END));
        arrowAt.setMargins(px(5), 0, px(5), 0);
        box.addView(arrow, arrowAt);
        TextView number = text("10", 17, IVORY, strong);
        number.setGravity(Gravity.CENTER);
        FrameLayout.LayoutParams numberAt = at(WRAP, WRAP, Gravity.CENTER);
        numberAt.setMargins(backwards ? px(12) : 0, 0, backwards ? 0 : px(12), 0);
        box.addView(number, numberAt);
        if (backwards) backStep = number;
        else aheadStep = number;
        tap(box, 32, 0x24FFFFFF, () -> send("jump", "v", backwards ? -look.step() : look.step()));
        return box;
    }

    /* ---------- Gestes ---------- */

    private static final int NONE = 0, SCRUB = 1, LIGHT = 2, SOUND = 3;
    private int sliding = NONE;
    private boolean scrubbing, boosting;
    private float startLevel, scrubTo;
    private long skipAt;
    private int skipSide, skipTotal;

    @SuppressLint("ClickableViewAccessibility")
    private void buildGestures() {
        // La surface qui écoute les gestes : toucher, double toucher, glisser, appui long.
        View gestures = new View(this);
        GestureDetector detector = new GestureDetector(this, new GestureDetector.SimpleOnGestureListener() {
            @Override
            public boolean onDown(@NonNull MotionEvent e) {
                return true;
            }

            @Override
            public boolean onSingleTapUp(@NonNull MotionEvent e) {
                // Après un double toucher, chaque toucher du même côté saute encore.
                int side = side(e.getX());
                if (!locked && !live && side != 0 && side == skipSide && System.currentTimeMillis() - skipAt < 650) {
                    skip(side, e.getX(), e.getY());
                    return true;
                }
                return false;
            }

            @Override
            public boolean onSingleTapConfirmed(@NonNull MotionEvent e) {
                if (System.currentTimeMillis() - skipAt < 700) return true;
                if (locked) {
                    showUnlock();
                } else if (chatBar.getVisibility() == View.VISIBLE) {
                    chatBar.setVisibility(View.GONE);
                } else if (pauseScreen.getVisibility() == View.VISIBLE || controls.getVisibility() != View.VISIBLE) {
                    touched();
                } else if (playing || hold) {
                    touchedAt = 0;
                } else {
                    // En pause, toucher hors des boutons reprend la lecture.
                    send("toggle");
                }
                refreshOverlay();
                return true;
            }

            @Override
            public boolean onDoubleTap(@NonNull MotionEvent e) {
                if (locked) return true;
                int side = side(e.getX());
                if (live || side == 0) send("toggle");
                else skip(side, e.getX(), e.getY());
                return true;
            }

            @Override
            public boolean onScroll(MotionEvent from, @NonNull MotionEvent to, float dx, float dy) {
                if (from == null || locked || boosting || !look.flag("gestures", true)) return false;
                float x = to.getX() - from.getX(), y = to.getY() - from.getY();
                if (sliding == NONE) {
                    // Les gestes partis du bord sont ceux d'Android.
                    if (from.getY() < 36 * dp || from.getY() > root.getHeight() - 28 * dp) return false;
                    if (Math.abs(x) > Math.abs(y) * 1.4f) {
                        if (live || duration <= 0) return false;
                        sliding = SCRUB;
                        scrubbing = true;
                        startLevel = (float) position;
                        scrubTo = (float) position;
                    } else if (Math.abs(y) > Math.abs(x) * 1.4f) {
                        sliding = from.getX() < root.getWidth() / 2f ? LIGHT : SOUND;
                        startLevel = sliding == LIGHT ? brightness() : volume();
                    } else {
                        return false;
                    }
                }
                if (sliding == SCRUB) {
                    // Toute la largeur vaut trois minutes, ou le film entier s'il est court.
                    float span = (float) Math.min(duration, 180);
                    scrubTo = (float) Math.max(0, Math.min(duration - 1, startLevel + x / root.getWidth() * span));
                    float moved = scrubTo - startLevel;
                    showPeek(clockOf((long) scrubTo) + "   " + (moved < 0 ? "−" : "+") + clockOf((long) Math.abs(moved)));
                    bar.set((float) (scrubTo / duration));
                } else {
                    float level = Math.max(0, Math.min(1, startLevel - y / (root.getHeight() * 0.72f)));
                    if (sliding == LIGHT) setBrightness(level);
                    else setVolume(level);
                    showHud(sliding == LIGHT ? R.drawable.i_eye : level <= 0.001f ? R.drawable.i_mute : R.drawable.i_volume, level);
                }
                return true;
            }

            @Override
            public void onLongPress(@NonNull MotionEvent e) {
                // Appui long : deux fois plus vite, tant qu'on tient.
                if (locked || live || inParty || player == null || !playing || !look.flag("gestures", true)) return;
                boosting = true;
                gestures.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
                player.setPlaybackParameters(new PlaybackParameters(2f));
                showPeek("Vitesse ×2");
                touchedAt = 0;
            }
        });
        gestures.setOnTouchListener((v, e) -> {
            boolean handled = detector.onTouchEvent(e);
            int action = e.getActionMasked();
            if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
                if (sliding == SCRUB) {
                    scrubbing = false;
                    fade(peek, false, 200);
                    if (action == MotionEvent.ACTION_UP) send("seek", "v", scrubTo);
                } else if (sliding != NONE) {
                    handler.removeCallbacks(hideHud);
                    handler.postDelayed(hideHud, 500);
                }
                sliding = NONE;
                if (boosting) {
                    boosting = false;
                    fade(peek, false, 200);
                    applySpeed();
                }
            }
            return handled;
        });
        root.addView(gestures, at(FILL, FILL, Gravity.CENTER));
    }

    /** -1 à gauche, 1 à droite, 0 au milieu. */
    private int side(float x) {
        float w = root.getWidth();
        return x < w * 0.36f ? -1 : x > w * 0.64f ? 1 : 0;
    }

    private void skip(int side, float x, float y) {
        long now = System.currentTimeMillis();
        skipTotal = side == skipSide && now - skipAt < 900 ? skipTotal + look.step() : look.step();
        skipSide = side;
        skipAt = now;
        send("jump", "v", side * look.step());
        root.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP);
        // Une onde part du doigt, avec le total sauté.
        GradientDrawable wave = new GradientDrawable();
        wave.setShape(GradientDrawable.OVAL);
        wave.setColor(0x30FFFFFF);
        ripple.setBackground(wave);
        ripple.setVisibility(View.VISIBLE);
        ripple.setX(x - px(210));
        ripple.setY(y - px(210));
        ripple.animate().cancel();
        ripple.setScaleX(0.1f);
        ripple.setScaleY(0.1f);
        ripple.setAlpha(1);
        ripple.animate().scaleX(1).scaleY(1).alpha(0).setDuration(520).setInterpolator(new DecelerateInterpolator())
                .withEndAction(() -> ripple.setVisibility(View.GONE)).start();
        showPeek((side < 0 ? "−" : "+") + skipTotal + " s");
        peek.setTranslationX(side * root.getWidth() * 0.3f);
        handler.removeCallbacks(hidePeek);
        handler.postDelayed(hidePeek, 750);
    }

    private final Runnable hidePeek = () -> fade(peek, false, 200);
    private final Runnable hideHud = () -> fade(hud, false, 220);

    private static String clockOf(long s) {
        return s >= 3600 ? String.format(Locale.ROOT, "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60)
                : String.format(Locale.ROOT, "%d:%02d", s / 60, s % 60);
    }

    private void showPeek(String value) {
        handler.removeCallbacks(hidePeek);
        peek.setTranslationX(0);
        peek.setTranslationY(0);
        peek.setText(value);
        if (peek.getVisibility() != View.VISIBLE || peek.getTag() == null || !(Boolean) peek.getTag()) {
            peek.setScaleX(0.8f);
            peek.setScaleY(0.8f);
            peek.animate().scaleX(1).scaleY(1).setDuration(220).setInterpolator(new OvershootInterpolator(2f)).start();
        }
        peek.setTag(true);
        peek.setAlpha(1);
        peek.setVisibility(View.VISIBLE);
    }

    private float brightness() {
        float now = getWindow().getAttributes().screenBrightness;
        if (now >= 0) return now;
        return Settings.System.getInt(getContentResolver(), Settings.System.SCREEN_BRIGHTNESS, 128) / 255f;
    }

    private void setBrightness(float level) {
        WindowManager.LayoutParams p = getWindow().getAttributes();
        p.screenBrightness = Math.max(0.02f, level);
        getWindow().setAttributes(p);
    }

    private float volume() {
        AudioManager audio = (AudioManager) getSystemService(AUDIO_SERVICE);
        return audio.getStreamVolume(AudioManager.STREAM_MUSIC) / (float) Math.max(1, audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC));
    }

    private void setVolume(float level) {
        AudioManager audio = (AudioManager) getSystemService(AUDIO_SERVICE);
        audio.setStreamVolume(AudioManager.STREAM_MUSIC, Math.round(level * audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC)), 0);
    }

    private void buildHud() {
        peek = text("", 17, IVORY, strong);
        peek.setPadding(px(22), px(13), px(22), px(13));
        peek.setBackground(round(0xD911131E, 26 * dp));
        peek.setVisibility(View.GONE);
        root.addView(peek, at(WRAP, WRAP, Gravity.CENTER));

        hud = new FrameLayout(this);
        hudBox = row();
        hudBox.setPadding(px(18), px(12), px(22), px(12));
        hudBox.setBackground(round(0xD911131E, 26 * dp));
        hudIcon = icon(R.drawable.i_volume, IVORY, 0);
        hudBox.addView(hudIcon, new LinearLayout.LayoutParams(px(22), px(22)));
        hudLevel = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        hudLevel.setMax(1000);
        hudLevel.setProgressBackgroundTintList(ColorStateList.valueOf(0x66FFFFFF));
        hudBox.addView(hudLevel, margin(px(150), px(6), px(14), 0, px(14), 0));
        hudText = text("", 13, IVORY, strong);
        hudBox.addView(hudText, new LinearLayout.LayoutParams(px(42), WRAP));
        hud.addView(hudBox, at(WRAP, WRAP, Gravity.CENTER));
        hud.setVisibility(View.INVISIBLE);
        FrameLayout.LayoutParams hudAt = at(WRAP, WRAP, Gravity.TOP | Gravity.CENTER_HORIZONTAL);
        hudAt.topMargin = px(24);
        root.addView(hud, hudAt);
    }

    private void showHud(int resource, float level) {
        handler.removeCallbacks(hideHud);
        hudIcon.setImageResource(resource);
        hudLevel.setProgress(Math.round(level * 1000));
        hudText.setText(Math.round(level * 100) + " %");
        fade(hud, true, 120);
    }

    /* ---------- Verrou ---------- */

    private void buildUnlock() {
        unlock = new FrameLayout(this);
        TextView button = pill("Déverrouiller", R.drawable.i_lock, () -> setLocked(false));
        unlock.addView(button, at(WRAP, WRAP, Gravity.CENTER));
        unlock.setVisibility(View.INVISIBLE);
        FrameLayout.LayoutParams where = at(WRAP, WRAP, Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL);
        where.bottomMargin = px(22);
        root.addView(unlock, where);
    }

    private final Runnable hideUnlock = () -> fade(unlock, false, 300);

    private void showUnlock() {
        fade(unlock, true, 160);
        handler.removeCallbacks(hideUnlock);
        handler.postDelayed(hideUnlock, 2600);
    }

    private void setLocked(boolean on) {
        locked = on;
        if (on) {
            showPeek("Écran verrouillé");
            handler.postDelayed(hidePeek, 1200);
            showUnlock();
        } else {
            handler.removeCallbacks(hideUnlock);
            fade(unlock, false, 160);
            touched();
        }
        refreshOverlay();
    }

    /* ---------- Écran de pause ---------- */

    /** L'écran de pause : titre illustré, épisode et résumé, rien d'autre. */
    private void buildPauseScreen() {
        pauseScreen = new FrameLayout(this);
        View veil = new View(this);
        veil.setBackground(new GradientDrawable(GradientDrawable.Orientation.LEFT_RIGHT, new int[]{0xF205060A, 0xB305060A, 0x2605060A}));
        pauseScreen.addView(veil, at(FILL, FILL, Gravity.CENTER));
        LinearLayout words = column();
        pauseWords = words;
        words.addView(text("Vous regardez", 13, 0x99F4F0E8, body));
        pauseLogo = new ImageView(this);
        pauseLogo.setAdjustViewBounds(true);
        pauseLogo.setScaleType(ImageView.ScaleType.FIT_START);
        pauseLogo.setMaxWidth(px(320));
        pauseLogo.setMaxHeight(px(112));
        pauseLogo.setVisibility(View.GONE);
        words.addView(pauseLogo, margin(WRAP, WRAP, 0, px(12), 0, 0));
        pauseTitle = text("", 34, IVORY, display);
        pauseTitle.setMaxLines(2);
        words.addView(pauseTitle, margin(WRAP, WRAP, 0, px(10), 0, 0));
        pauseSub = text("", 17, IVORY, strong);
        words.addView(pauseSub, margin(WRAP, WRAP, 0, px(14), 0, 0));
        pauseMeta = text("", 12, 0x99F4F0E8, strong);
        words.addView(pauseMeta, margin(WRAP, WRAP, 0, px(8), 0, 0));
        pauseText = text("", 13, 0xCCF4F0E8, body);
        pauseText.setMaxLines(4);
        pauseText.setEllipsize(TextUtils.TruncateAt.END);
        pauseText.setLineSpacing(px(4), 1);
        words.addView(pauseText, margin(px(430), WRAP, 0, px(12), 0, 0));
        FrameLayout.LayoutParams wordsAt = at(WRAP, WRAP, Gravity.CENTER_VERTICAL | Gravity.START);
        wordsAt.leftMargin = px(54);
        pauseScreen.addView(words, wordsAt);
        pauseScreen.setVisibility(View.INVISIBLE);
        root.addView(pauseScreen, at(FILL, FILL, Gravity.CENTER));
    }

    /* ---------- Panneaux ---------- */

    private void buildPanel() {
        panel = new FrameLayout(this);
        panel.setClickable(true);
        panel.setOnClickListener(v -> closePanel());
        sheet = column();
        sheet.setClickable(true);
        sheet.setPadding(px(18), px(18), px(14), 0);
        GradientDrawable back = new GradientDrawable();
        back.setColor(0xF711131E);
        back.setCornerRadii(new float[]{26 * dp, 26 * dp, 0, 0, 0, 0, 26 * dp, 26 * dp});
        sheet.setBackground(back);
        LinearLayout top = row();
        panelTitle = text("", 20, IVORY, display);
        panelTitle.setPadding(px(10), 0, 0, 0);
        top.addView(panelTitle, flex());
        ImageView close = icon(R.drawable.i_close, IVORY, 9);
        tap(close, 18, 0x1FFFFFFF, this::closePanel);
        top.addView(close, new LinearLayout.LayoutParams(px(36), px(36)));
        sheet.addView(top, margin(FILL, WRAP, 0, 0, 0, px(8)));
        ScrollView scroll = new ScrollView(this);
        scroll.setVerticalScrollBarEnabled(false);
        panelBody = column();
        panelBody.setPadding(0, 0, 0, px(20));
        scroll.addView(panelBody);
        sheet.addView(scroll, new LinearLayout.LayoutParams(FILL, 0, 1));
        panel.addView(sheet, at(px(370), FILL, Gravity.END));
        panel.setVisibility(View.GONE);
        root.addView(panel, at(FILL, FILL, Gravity.CENTER));
    }

    private void openPanel() {
        if (panelOpen()) return;
        panel.setVisibility(View.VISIBLE);
        panel.setBackgroundColor(0x6605060A);
        panel.setAlpha(0);
        panel.animate().alpha(1).setDuration(180).withEndAction(null).start();
        sheet.setTranslationX(380 * dp);
        sheet.animate().translationX(0).setDuration(340).setInterpolator(new DecelerateInterpolator(2.2f)).start();
        // Les lignes entrent l'une après l'autre.
        for (int i = 0; i < Math.min(12, panelBody.getChildCount()); i++) {
            View child = panelBody.getChildAt(i);
            child.setAlpha(0);
            child.setTranslationX(30 * dp);
            child.animate().alpha(1).translationX(0).setStartDelay(90 + i * 35L).setDuration(260).start();
        }
        refreshOverlay();
    }

    private void closePanel() {
        if (!panelOpen()) return;
        sheet.animate().translationX(380 * dp).setDuration(220).start();
        panel.animate().alpha(0).setDuration(220).withEndAction(() -> {
            panel.setVisibility(View.GONE);
            touched();
        }).start();
    }

    private void section(String name) {
        TextView head = text(name, 12, PERI, strong);
        head.setPadding(px(10), px(14), 0, px(8));
        panelBody.addView(head);
    }

    private void showPanel(JSONObject data) throws JSONException {
        panelTitle.setText("quality".equals(data.optString("name")) ? "Qualité" : "Audio et sous-titres");
        panelBody.removeAllViews();
        JSONArray sections = data.getJSONArray("sections");
        for (int s = 0; s < sections.length(); s++) {
            JSONObject group = sections.getJSONObject(s);
            if (sections.length() > 1) section(group.optString("name"));
            JSONArray rows = group.getJSONArray("rows");
            for (int i = 0; i < rows.length(); i++) {
                JSONObject r = rows.getJSONObject(i);
                boolean on = r.optBoolean("on");
                String id = r.optString("id"), hint = r.optString("hint");
                LinearLayout line = row();
                line.setPadding(px(12), px(12), px(12), px(12));
                LinearLayout words = column();
                words.addView(text(r.optString("label"), 14, on ? look.accent() : IVORY, on ? strong : body));
                if (!hint.isEmpty()) words.addView(text(hint, 11, 0x80F4F0E8, body), margin(WRAP, WRAP, 0, px(3), 0, 0));
                line.addView(words, flex());
                if (on) line.addView(icon(R.drawable.i_check, look.accent(), 0), new LinearLayout.LayoutParams(px(18), px(18)));
                tap(line, 14, on ? (look.accent() & 0x00FFFFFF) | 0x1F000000 : 0x00000000, () -> {
                    closePanel();
                    send("pick", "id", id);
                });
                panelBody.addView(line);
            }
        }
        openPanel();
    }

    /** Une rangée de choix : une pastille par valeur, celle du moment dans la couleur choisie. */
    private void choice(String label, String name, int fallback, String[] values) {
        section(label);
        LinearLayout line = row();
        int current = Math.max(0, Math.min(values.length - 1, look.get(name, fallback)));
        for (int i = 0; i < values.length; i++) {
            final int pick = i;
            boolean on = i == current;
            TextView t = text(values[i], 12, on ? INK : IVORY, strong);
            t.setGravity(Gravity.CENTER);
            t.setSingleLine();
            t.setPadding(px(2), px(11), px(2), px(11));
            tap(t, 18, on ? look.accent() : 0x17FFFFFF, () -> {
                look.set(name, pick);
                dressUp();
                applySpeed();
                fillLook();
            });
            line.addView(t, margin(0, WRAP, 0, 0, px(6), 0));
            ((LinearLayout.LayoutParams) t.getLayoutParams()).weight = 1;
        }
        panelBody.addView(line);
    }

    /** « Mon lecteur » : tout ce qui se règle à son goût. */
    private void fillLook() {
        panelBody.removeAllViews();
        // Un aperçu des sous-titres tels qu'ils seront.
        TextView sample = text("Voilà à quoi ils ressemblent.", look.subtitleSize(), cue.getCurrentTextColor(), strong);
        sample.setGravity(Gravity.CENTER);
        if (look.get("back", 0) == 0) sample.setShadowLayer(6 * dp, 0, 1.5f * dp, Color.BLACK);
        if (look.get("back", 0) == 1) sample.setBackground(round(0xB3000000, 10 * dp));
        sample.setPadding(px(10), px(6), px(10), px(6));
        FrameLayout stage = new FrameLayout(this);
        stage.setBackground(new GradientDrawable(GradientDrawable.Orientation.TL_BR, new int[]{0xFF3B4266, 0xFF8A6A4A}));
        ((GradientDrawable) stage.getBackground()).setCornerRadius(16 * dp);
        stage.addView(sample, at(WRAP, WRAP, Gravity.CENTER));
        panelBody.addView(stage, margin(FILL, px(84), 0, 0, px(6), 0));
        choice("Taille des sous-titres", "size", 1, Look.SIZE_NAMES);
        choice("Couleur des sous-titres", "color", 0, Look.COLOR_NAMES);
        choice("Fond des sous-titres", "back", 0, Look.BACK_NAMES);
        choice("Place des sous-titres", "place", 0, Look.PLACE_NAMES);
        choice("Couleur du lecteur", "accent", 0, Look.ACCENT_NAMES);
        choice("Saut avant et arrière", "step", 1, new String[]{"5 s", "10 s", "15 s", "30 s"});
        if (!live && !inParty) choice("Vitesse", "speed", 1, Look.SPEED_NAMES);
        section("Images fluides (essai)");
        boolean fluid = look.flag("fluid", false);
        TextView smoother = text(fluid ? "Activées" : "Désactivées", 12, fluid ? INK : IVORY, strong);
        smoother.setGravity(Gravity.CENTER);
        smoother.setPadding(px(10), px(11), px(10), px(11));
        tap(smoother, 18, fluid ? look.accent() : 0x17FFFFFF, () -> {
            look.set("fluid", !look.flag("fluid", false));
            fluidRefused = null;
            applyFluid();
            fillLook();
        });
        panelBody.addView(smoother, margin(FILL, WRAP, 0, 0, px(6), 0));
        TextView about = text(fluidStatus(), 11, 0x80F4F0E8, body);
        about.setLineSpacing(px(3), 1);
        about.setPadding(px(8), px(8), px(8), 0);
        panelBody.addView(about);
        section("Gestes (glisser, appui long)");
        boolean gestures = look.flag("gestures", true);
        TextView toggle = text(gestures ? "Activés" : "Coupés", 12, gestures ? INK : IVORY, strong);
        toggle.setGravity(Gravity.CENTER);
        toggle.setPadding(px(10), px(11), px(10), px(11));
        tap(toggle, 18, gestures ? look.accent() : 0x17FFFFFF, () -> {
            look.set("gestures", !look.flag("gestures", true));
            fillLook();
        });
        panelBody.addView(toggle, margin(FILL, WRAP, 0, 0, px(6), 0));
        TextView help = text("Glisse à gauche pour la luminosité, à droite pour le son, en travers pour avancer. Garde le doigt appuyé pour aller deux fois plus vite.", 11, 0x80F4F0E8, body);
        help.setLineSpacing(px(3), 1);
        help.setPadding(px(8), px(10), px(8), 0);
        panelBody.addView(help);
    }

    private void showLook() {
        panelTitle.setText("Mon lecteur");
        fillLook();
        openPanel();
    }

    /* ---------- Images fluides ---------- */

    private SurfaceView smoothView;
    private ViewGroup imageSubsHome;
    private Smooth smooth;
    private Surface smoothInput;
    /** Pourquoi c'est coupé pour cette vidéo, le temps de cet écran. */
    private String fluidRefused;
    private float fluidRate;
    private int fluidDivisor;

    /** L'écran le plus rapide utile : 120 Hz donne 40 images/s, 90 Hz 45, 144 Hz 48. À 60 Hz, rien ne tombe juste. */
    @SuppressWarnings("deprecation")
    private android.view.Display.Mode fastMode() {
        android.view.Display screen = getWindowManager().getDefaultDisplay();
        android.view.Display.Mode now = screen.getMode(), best = null;
        int rank = 0;
        for (android.view.Display.Mode m : screen.getSupportedModes()) {
            if (m.getPhysicalWidth() != now.getPhysicalWidth() || m.getPhysicalHeight() != now.getPhysicalHeight()) continue;
            float hz = m.getRefreshRate();
            int score = Math.abs(hz - 120) < 2 ? 3 : Math.abs(hz - 90) < 2 ? 2 : Math.abs(hz - 144) < 2 ? 1 : 0;
            if (score > rank) {
                rank = score;
                best = m;
            }
        }
        return best;
    }

    private boolean tooHot() {
        return Build.VERSION.SDK_INT >= 29 && getSystemService(PowerManager.class).getCurrentThermalStatus() >= PowerManager.THERMAL_STATUS_MODERATE;
    }

    private String fluidUnavailable() {
        if (fluidRefused != null) return fluidRefused;
        boolean trial = (getApplicationInfo().flags & ApplicationInfo.FLAG_DEBUGGABLE) != 0;
        if (fastMode() == null && !trial) return "Cet écran est à 60 Hz : les images fluides y saccaderaient.";
        Format format = player == null ? null : player.getVideoFormat();
        if (format != null && "video/dolby-vision".equals(format.sampleMimeType))
            return "Pas sur les vidéos Dolby Vision, pour ne pas abîmer leurs couleurs.";
        if (format != null && format.frameRate > 35) return "Cette vidéo est déjà fluide.";
        if (format != null && format.colorInfo != null && (format.colorInfo.colorTransfer == C.COLOR_TRANSFER_ST2084 || format.colorInfo.colorTransfer == C.COLOR_TRANSFER_HLG))
            return "Pas sur les vidéos HDR, pour ne pas abîmer leurs couleurs.";
        return null;
    }

    private String fluidStatus() {
        String why = fluidUnavailable();
        if (why != null) return why;
        if (smooth != null) return "En marche : " + smooth.rate() + " images par seconde. Ça chauffe et consomme plus.";
        return "Le téléphone invente des images entre celles du film. Des petits défauts sont possibles autour des mouvements rapides.";
    }

    /** Les sous-titres en image se placent par rapport au film, pas à l'écran : on leur donne son rectangle. */
    private void placeImageSubs() {
        View images = video.getSubtitleView();
        if (imageSubsHome == null || images == null || player == null) return;
        VideoSize size = player.getVideoSize();
        float wide = size.width * size.pixelWidthHeightRatio, high = size.height;
        int w = FILL, h = FILL;
        // Film entier à l'écran (sans zoom) : le même calcul que l'image.
        if (!look.flag("zoom", false) && wide > 0 && high > 0 && root.getWidth() > 0) {
            float fit = Math.min(root.getWidth() / wide, root.getHeight() / high);
            w = Math.round(wide * fit);
            h = Math.round(high * fit);
        }
        images.setLayoutParams(at(w, h, Gravity.CENTER));
    }

    /** Met en place ou retire l'affichage fluide selon le réglage et ce que l'appareil permet. */
    private void applyFluid() {
        if (player == null) return;
        // Tant que le format n'est pas connu, on ne sait pas si la vidéo s'y prête.
        boolean wanted = look.flag("fluid", false) && fluidUnavailable() == null && (smoothView != null || player.getVideoFormat() != null);
        if (wanted && smoothView == null) {
            android.view.Display.Mode mode = fastMode();
            @SuppressWarnings("deprecation")
            float current = getWindowManager().getDefaultDisplay().getRefreshRate();
            fluidRate = mode != null ? mode.getRefreshRate() : current;
            // Version d'essai sur un écran à 60 Hz (téléphone virtuel) : on passe quand même par le même chemin.
            fluidDivisor = mode == null ? 1 : Math.max(2, Math.round(fluidRate / 42f));
            if (mode != null) {
                WindowManager.LayoutParams window = getWindow().getAttributes();
                window.preferredDisplayModeId = mode.getModeId();
                getWindow().setAttributes(window);
            }
            SurfaceView out = new SurfaceView(this);
            out.setZOrderMediaOverlay(true);
            out.getHolder().addCallback(fluidSurface);
            smoothView = out;
            root.addView(out, 1, at(FILL, FILL, Gravity.CENTER));
            // Les sous-titres en image (PGS, DVB) sont dessinés par le lecteur, sous cette surface : on les remonte.
            View images = video.getSubtitleView();
            if (images != null) {
                imageSubsHome = (ViewGroup) images.getParent();
                imageSubsHome.removeView(images);
                root.addView(images, 2, at(FILL, FILL, Gravity.CENTER));
                placeImageSubs();
            }
        } else if (!wanted && smoothView != null) {
            SurfaceView gone = smoothView;
            smoothView = null;
            root.removeView(gone);
            View images = video.getSubtitleView();
            if (images != null && imageSubsHome != null) {
                root.removeView(images);
                imageSubsHome.addView(images);
                imageSubsHome = null;
            }
            WindowManager.LayoutParams window = getWindow().getAttributes();
            window.preferredDisplayModeId = 0;
            getWindow().setAttributes(window);
            // Le lecteur reprend sa propre surface, et redessine l'image même en pause.
            video.setPlayer(null);
            video.setPlayer(player);
            redraw();
        }
    }

    private void redraw() {
        if (player != null && loaded && !live) player.seekTo(player.getCurrentPosition());
    }

    private void wire() {
        if (player != null && smoothInput != null) player.setVideoSurface(smoothInput);
    }

    private final SurfaceHolder.Callback fluidSurface = new SurfaceHolder.Callback() {
        @Override
        public void surfaceCreated(@NonNull SurfaceHolder holder) {
            boolean trial = fastMode() == null;
            smooth = new Smooth(holder.getSurface(), fluidRate, fluidDivisor, trial, handler, new Smooth.Listener() {
                @Override
                public void ready(Surface input) {
                    if (smooth == null || player == null) return;
                    smoothInput = input;
                    VideoSize size = player.getVideoSize();
                    smooth.video(Math.round(size.width * size.pixelWidthHeightRatio), size.height);
                    look.set("fluid-weak", false);
                    wire();
                    redraw();
                    // Une fois la fréquence mesurée, le réglage dit à combien d'images on est.
                    handler.postDelayed(() -> {
                        if (smooth != null && panelOpen() && "Mon lecteur".contentEquals(panelTitle.getText())) fillLook();
                    }, 2000);
                }

                @Override
                public void gaveUp(String why, boolean forGood) {
                    fluidRefused = why;
                    // Trop faible deux essais de suite : inutile de recommencer à chaque vidéo.
                    if (forGood) {
                        if (look.flag("fluid-weak", false)) look.set("fluid", false);
                        look.set("fluid-weak", true);
                    }
                    Toast.makeText(PlayerActivity.this, why, Toast.LENGTH_LONG).show();
                    applyFluid();
                    if (panelOpen() && "Mon lecteur".contentEquals(panelTitle.getText())) fillLook();
                }
            });
            smooth.zoom(look.flag("zoom", false));
        }

        @Override
        public void surfaceChanged(@NonNull SurfaceHolder holder, int format, int width, int height) {
            if (smooth != null) smooth.surface(width, height);
        }

        @Override
        public void surfaceDestroyed(@NonNull SurfaceHolder holder) {
            if (player != null && smoothInput != null) player.clearVideoSurface(smoothInput);
            smoothInput = null;
            if (smooth != null) smooth.release();
            smooth = null;
        }
    };

    /* ---------- Salon ---------- */

    private void buildChat() {
        chatBar = column();
        chatBar.setPadding(px(18), px(10), px(18), px(10));
        chatBar.setBackgroundColor(0xF211131E);
        chatBar.setClickable(true);
        LinearLayout faces = row();
        faces.setGravity(Gravity.CENTER);
        for (String emoji : new String[]{"❤️", "😂", "😮", "😢", "👏", "🔥"}) {
            TextView t = text(emoji, 22, IVORY, body);
            t.setPadding(px(14), px(6), px(14), px(6));
            tap(t, 12, 0x00000000, () -> send("react", "v", emoji));
            faces.addView(t);
        }
        chatBar.addView(faces);
        LinearLayout line = row();
        chatInput = new EditText(this);
        chatInput.setHint("Écrire au salon…");
        chatInput.setHintTextColor(0x66F4F0E8);
        chatInput.setTextColor(IVORY);
        chatInput.setTextSize(14);
        chatInput.setTypeface(body);
        chatInput.setSingleLine();
        chatInput.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
        // En paysage, le clavier ne doit pas couvrir tout l'écran.
        chatInput.setImeOptions(EditorInfo.IME_ACTION_SEND | EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN);
        chatInput.setBackground(round(0x14FFFFFF, 14 * dp));
        chatInput.setPadding(px(14), px(10), px(14), px(10));
        chatInput.setOnEditorActionListener((v, id, e) -> {
            sendChat();
            return true;
        });
        line.addView(chatInput, flex());
        line.addView(pill("Envoyer", 0, this::sendChat), margin(WRAP, WRAP, px(8), 0, 0, 0));
        chatBar.addView(line, margin(FILL, WRAP, 0, px(6), 0, 0));
        chatBar.setVisibility(View.GONE);
        root.addView(chatBar, at(FILL, WRAP, Gravity.TOP));
    }

    private void openChat() {
        chatBar.setVisibility(View.VISIBLE);
        chatInput.requestFocus();
        ((InputMethodManager) getSystemService(INPUT_METHOD_SERVICE)).showSoftInput(chatInput, InputMethodManager.SHOW_IMPLICIT);
    }

    private void sendChat() {
        String value = chatInput.getText().toString().trim();
        if (!value.isEmpty()) send("chat", "v", value);
        chatInput.setText("");
        ((InputMethodManager) getSystemService(INPUT_METHOD_SERVICE)).hideSoftInputFromWindow(chatInput.getWindowToken(), 0);
        chatBar.setVisibility(View.GONE);
        touched();
    }

    /** La barre d'avancement : on la fait glisser pour se déplacer, l'heure visée s'affiche au-dessus. */
    private final class Bar extends View {
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final RectF box = new RectF();
        private float ratio, grow;
        boolean dragging;

        Bar(Context c) {
            super(c);
        }

        void set(float value) {
            float next = Math.max(0, Math.min(1, value));
            if (Math.abs(next - ratio) > 0.0001f) {
                ratio = next;
                invalidate();
            }
        }

        @Override
        protected void onDraw(@NonNull Canvas canvas) {
            float w = getWidth(), h = getHeight(), thick = (4 + 4 * grow) * dp, r = (7 + 4 * grow) * dp;
            float left = 10 * dp, right = w - 10 * dp, x = left + (right - left) * ratio;
            int accent = look.accent();
            paint.setColor(0x40FFFFFF);
            box.set(left, (h - thick) / 2, right, (h + thick) / 2);
            canvas.drawRoundRect(box, thick, thick, paint);
            paint.setColor(accent);
            box.set(left, (h - thick) / 2, x, (h + thick) / 2);
            canvas.drawRoundRect(box, thick, thick, paint);
            // Un halo sous le point, plus large quand on le tient.
            paint.setColor((accent & 0x00FFFFFF) | 0x40000000);
            canvas.drawCircle(x, h / 2, r + (3 + 5 * grow) * dp, paint);
            paint.setColor(accent);
            canvas.drawCircle(x, h / 2, r, paint);
        }

        private void swell(float to) {
            ValueAnimator a = ValueAnimator.ofFloat(grow, to).setDuration(160);
            a.addUpdateListener(v -> {
                grow = (float) v.getAnimatedValue();
                invalidate();
            });
            a.start();
        }

        @Override
        @SuppressLint("ClickableViewAccessibility")
        public boolean onTouchEvent(MotionEvent e) {
            float left = 10 * dp, span = Math.max(1, getWidth() - 20 * dp);
            float value = Math.max(0, Math.min(1, (e.getX() - left) / span));
            touched();
            switch (e.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    getParent().requestDisallowInterceptTouchEvent(true);
                    dragging = true;
                    swell(1);
                    set(value);
                    break;
                case MotionEvent.ACTION_MOVE:
                    set(value);
                    break;
                case MotionEvent.ACTION_UP:
                    dragging = false;
                    swell(0);
                    set(value);
                    fade(peek, false, 200);
                    send("seek", "v", value * duration);
                    return true;
                case MotionEvent.ACTION_CANCEL:
                    dragging = false;
                    swell(0);
                    fade(peek, false, 200);
                    break;
                default:
                    break;
            }
            if (dragging) {
                String at = clockOf((long) (value * duration));
                clockNow.setText(at);
                showPeek(at);
                peek.setTranslationY(-root.getHeight() * 0.22f);
            }
            return true;
        }
    }
}
