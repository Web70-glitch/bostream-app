package app.bostream;

import android.graphics.SurfaceTexture;
import android.opengl.EGL14;
import android.opengl.EGLConfig;
import android.opengl.EGLContext;
import android.opengl.EGLDisplay;
import android.opengl.EGLExt;
import android.opengl.EGLSurface;
import android.opengl.GLES11Ext;
import android.opengl.GLES30;
import android.os.Handler;
import android.os.HandlerThread;
import android.util.Log;
import android.view.Choreographer;
import android.view.Surface;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.FloatBuffer;

/**
 * Images fluides : le film (24 images/s) est affiché à 40, 45 ou 48 images/s en inventant les images entre deux.
 *
 * Le décodeur écrit dans une texture ; pour chaque paire d'images on cherche une fois le mouvement (des
 * correspondances de petits blocs, du grossier au fin), puis chaque image affichée déplace les deux voisines le
 * long de ce mouvement. Là où elles ne s'accordent pas (objet qui apparaît), un fondu des deux ; à un changement
 * de plan, l'image d'origine la plus proche. Tout se passe sur la puce graphique, sur un fil à part.
 */
final class Smooth implements SurfaceTexture.OnFrameAvailableListener, Choreographer.FrameCallback {
    interface Listener {
        /** La surface où le décodeur doit écrire. */
        void ready(Surface input);

        /** Revenir à l'affichage normal ; « forGood » : ce téléphone ne peut pas, couper le réglage. */
        void gaveUp(String why, boolean forGood);
    }

    private static final int FRAMES = 4;
    /** Retard de l'image sur le son : le temps d'avoir l'image suivante sous la main. */
    private static final long DELAY = 40_000_000L;

    private final HandlerThread thread = new HandlerThread("bostream-fluide");
    private final Handler gl;
    private final Handler main;
    private final Listener listener;
    /** La durée réelle d'un rafraîchissement, mesurée : un écran peut refuser la fréquence demandée. */
    private long period;
    private volatile int divisor;
    private final boolean trial;
    private long last;
    private int samples, wrong;

    private EGLDisplay display = EGL14.EGL_NO_DISPLAY;
    private EGLContext context = EGL14.EGL_NO_CONTEXT;
    private EGLSurface window = EGL14.EGL_NO_SURFACE;
    private SurfaceTexture source;
    private Surface input;
    private int external;
    private final float[] matrix = new float[16];

    private int copy, luma, search, smooth, warp, cut;
    private FloatBuffer quad;

    private final Target[] frames = new Target[FRAMES];
    private final long[] stamps = new long[FRAMES];
    private int newest = -1, count;

    /** Les images en gris, en trois tailles : grossière, moyenne, fine. */
    private Target[][] gray = new Target[FRAMES][3];
    private final Target[] motion = new Target[3];
    private Target field, broken, trialScreen;
    private int pairA = -1, pairB = -1;

    private volatile int videoWidth = 1920, videoHeight = 1080;
    private volatile int surfaceWidth, surfaceHeight;
    private volatile boolean zoom, stopped;
    /** 3 niveaux de recherche (fin) ou 2 (léger). */
    private int levels = 3;
    private long vsync, lastStill;
    private long watchStart;
    private int made, late, strikes, calm, quick;

    Smooth(Surface output, float refresh, int divisor, boolean trial, Handler main, Listener listener) {
        this.trial = trial;
        this.period = (long) (1e9 / refresh);
        this.divisor = divisor;
        this.main = main;
        this.listener = listener;
        thread.start();
        gl = new Handler(thread.getLooper());
        gl.post(() -> {
            try {
                start(output);
            } catch (RuntimeException e) {
                Log.w("bostream", "images fluides : " + e.getMessage());
                giveUp("Ce téléphone ne permet pas les images fluides.");
            }
        });
    }

    /** Images par seconde réellement visées. */
    int rate() {
        return (int) Math.round(1e9 / period / divisor);
    }

    void video(int width, int height) {
        if (width > 0 && height > 0) {
            videoWidth = width;
            videoHeight = height;
        }
    }

    void surface(int width, int height) {
        surfaceWidth = width;
        surfaceHeight = height;
    }

    void zoom(boolean on) {
        zoom = on;
    }

    /** Ne rend la main qu'une fois tout libéré : la surface d'affichage disparaît juste après. */
    void release() {
        stopped = true;
        gl.post(() -> {
            Choreographer.getInstance().removeFrameCallback(this);
            if (input != null) input.release();
            if (source != null) source.release();
            if (display != EGL14.EGL_NO_DISPLAY) {
                EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT);
                if (window != EGL14.EGL_NO_SURFACE) EGL14.eglDestroySurface(display, window);
                if (context != EGL14.EGL_NO_CONTEXT) EGL14.eglDestroyContext(display, context);
                EGL14.eglReleaseThread();
            }
            thread.quit();
        });
        try {
            thread.join(800);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
    }

    private void giveUp(String why) {
        giveUp(why, false);
    }

    private void giveUp(String why, boolean forGood) {
        if (stopped) return;
        stopped = true;
        main.post(() -> listener.gaveUp(why, forGood));
    }

    /* ---------- Mise en route ---------- */

    private void start(Surface output) {
        display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY);
        int[] version = new int[2];
        check(EGL14.eglInitialize(display, version, 0, version, 1), "eglInitialize");
        int[] wanted = {EGL14.EGL_RED_SIZE, 8, EGL14.EGL_GREEN_SIZE, 8, EGL14.EGL_BLUE_SIZE, 8,
                EGL14.EGL_RENDERABLE_TYPE, EGLExt.EGL_OPENGL_ES3_BIT_KHR, EGL14.EGL_NONE};
        EGLConfig[] found = new EGLConfig[1];
        int[] n = new int[1];
        check(EGL14.eglChooseConfig(display, wanted, 0, found, 0, 1, n, 0) && n[0] > 0, "eglChooseConfig");
        context = EGL14.eglCreateContext(display, found[0], EGL14.EGL_NO_CONTEXT, new int[]{EGL14.EGL_CONTEXT_CLIENT_VERSION, 3, EGL14.EGL_NONE}, 0);
        check(context != EGL14.EGL_NO_CONTEXT, "eglCreateContext");
        window = EGL14.eglCreateWindowSurface(display, found[0], output, new int[]{EGL14.EGL_NONE}, 0);
        check(window != EGL14.EGL_NO_SURFACE && EGL14.eglMakeCurrent(display, window, window, context), "eglMakeCurrent");

        quad = ByteBuffer.allocateDirect(32).order(ByteOrder.nativeOrder()).asFloatBuffer();
        quad.put(new float[]{-1, -1, 1, -1, -1, 1, 1, 1}).position(0);
        copy = program(COPY);
        luma = program(LUMA);
        search = program(SEARCH);
        smooth = program(SMOOTH);
        warp = program(WARP);
        cut = program(CUT);
        broken = new Target(1, 1, GLES30.GL_NEAREST);

        int[] id = new int[1];
        GLES30.glGenTextures(1, id, 0);
        external = id[0];
        GLES30.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, external);
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_MIN_FILTER, GLES30.GL_LINEAR);
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_MAG_FILTER, GLES30.GL_LINEAR);
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_WRAP_S, GLES30.GL_CLAMP_TO_EDGE);
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_WRAP_T, GLES30.GL_CLAMP_TO_EDGE);
        source = new SurfaceTexture(external);
        source.setOnFrameAvailableListener(this, gl);
        input = new Surface(source);

        bench();
        if (stopped) return;
        Surface ready = input;
        main.post(() -> {
            if (!stopped) listener.ready(ready);
        });
        Choreographer.getInstance().postFrameCallback(this);
    }

    /** Une recherche et un affichage à blanc, chronométrés : on choisit le niveau que le téléphone tient. */
    private void bench() {
        for (levels = 3; levels >= 2; levels--) {
            allocate(1280, 720);
            count = 2;
            stamps[0] = 0;
            stamps[1] = 1;
            prepareGray(0);
            prepareGray(1);
            // La surface d'affichage n'a pas encore de taille : on compose dans une image de même taille qu'un écran.
            if (trialScreen == null) trialScreen = new Target(1920, 1080, GLES30.GL_LINEAR);
            // Quelques tours à blanc : la puce graphique monte en fréquence.
            for (int i = 0; i < 4; i++) {
                pairA = -1;
                estimate(0, 1);
                compose(0, 1, 0.5f, trialScreen);
                GLES30.glFinish();
            }
            long t0 = System.nanoTime();
            for (int i = 0; i < 3; i++) {
                pairA = -1;
                estimate(0, 1);
                compose(0, 1, 0.5f, trialScreen);
                compose(0, 1, 0.3f, trialScreen);
                GLES30.glFinish();
            }
            // 24 recherches et une quarantaine d'images composées par seconde.
            double each = (System.nanoTime() - t0) / 3.0;
            double load = each * 24 / 1e9;
            Log.i("bostream", "images fluides : niveau " + levels + ", charge estimée " + Math.round(load * 100) + " %");
            count = 0;
            pairA = pairB = -1;
            if (load < 0.6) {
                trialScreen.free();
                trialScreen = null;
                return;
            }
        }
        giveUp("Ce téléphone n'est pas assez puissant pour les images fluides.", true);
    }

    private void allocate(int width, int height) {
        if (frames[0] != null && frames[0].width == width && frames[0].height == height && motion[levels - 1] != null && field.width == motion[levels - 1].width) return;
        for (int i = 0; i < FRAMES; i++) {
            if (frames[i] != null) frames[i].free();
            frames[i] = new Target(width, height, GLES30.GL_LINEAR);
        }
        // La grille fine fait 480 de large au plus ; les deux autres en sont la moitié et le quart.
        int fine = Math.min(480, width / 2);
        int fineHeight = Math.max(8, fine * height / width);
        for (int level = 0; level < 3; level++) {
            int w = Math.max(8, fine >> (2 - level)), h = Math.max(8, fineHeight >> (2 - level));
            for (int i = 0; i < FRAMES; i++) {
                if (gray[i][level] != null) gray[i][level].free();
                gray[i][level] = new Target(w, h, GLES30.GL_LINEAR);
            }
            if (motion[level] != null) motion[level].free();
            motion[level] = new Target(w, h, GLES30.GL_LINEAR);
        }
        if (field != null) field.free();
        field = new Target(motion[levels - 1].width, motion[levels - 1].height, GLES30.GL_LINEAR);
        count = 0;
        newest = -1;
        pairA = pairB = -1;
    }

    /* ---------- Les images du film ---------- */

    @Override
    public void onFrameAvailable(SurfaceTexture texture) {
        if (stopped) return;
        try {
            texture.updateTexImage();
            texture.getTransformMatrix(matrix);
            long stamp = texture.getTimestamp();
            // On travaille en 1080p au plus : au-delà, le gain ne se voit pas sur un téléphone.
            float scale = Math.min(1f, 1920f / Math.max(1, videoWidth));
            allocate(Math.max(16, Math.round(videoWidth * scale)), Math.max(16, Math.round(videoHeight * scale)));
            // Un film déjà à 50 ou 60 images par seconde : le recomposer à 40-48 en ferait sauter.
            if (count > 0 && stamp > stamps[newest] && stamp - stamps[newest] < 22_000_000L) {
                if (++quick > 40) giveUp("Cette vidéo est déjà fluide : affichage normal.");
            } else quick = 0;
            // Un saut dans la vidéo : les anciennes images ne valent plus rien.
            if (count > 0 && (stamp <= stamps[newest] || stamp - stamps[newest] > 200_000_000L)) count = 0;
            newest = (newest + 1) % FRAMES;
            GLES30.glUseProgram(copy);
            bind(copy, "source", 0, GLES11Ext.GL_TEXTURE_EXTERNAL_OES, external);
            GLES30.glUniformMatrix4fv(GLES30.glGetUniformLocation(copy, "matrix"), 1, false, matrix, 0);
            draw(frames[newest]);
            stamps[newest] = stamp;
            count = Math.min(FRAMES, count + 1);
            if (newest == pairA || newest == pairB) pairA = pairB = -1;
            prepareGray(newest);
        } catch (RuntimeException e) {
            Log.w("bostream", "images fluides : " + e.getMessage());
            giveUp("Les images fluides se sont arrêtées.");
        }
    }

    private void prepareGray(int i) {
        GLES30.glUseProgram(luma);
        for (int level = 2; level >= 0; level--) {
            Target from = level == 2 ? frames[i] : gray[i][level + 1];
            bind(luma, "source", 0, GLES30.GL_TEXTURE_2D, from.texture);
            uniform(luma, "texel", 1f / from.width, 1f / from.height);
            draw(gray[i][level]);
        }
    }

    /* ---------- Le mouvement entre deux images ---------- */

    private void estimate(int a, int b) {
        if (a == pairA && b == pairB) return;
        GLES30.glUseProgram(search);
        for (int level = 0; level < levels; level++) {
            Target out = motion[level];
            bind(search, "first", 0, GLES30.GL_TEXTURE_2D, gray[a][level].texture);
            bind(search, "second", 1, GLES30.GL_TEXTURE_2D, gray[b][level].texture);
            bind(search, "coarse", 2, GLES30.GL_TEXTURE_2D, level > 0 ? motion[level - 1].texture : 0);
            uniform(search, "texel", 1f / out.width, 1f / out.height);
            GLES30.glUniform1i(GLES30.glGetUniformLocation(search, "seeded"), level > 0 ? 1 : 0);
            GLES30.glUniform1i(GLES30.glGetUniformLocation(search, "reach"), level > 0 ? 1 : 3);
            draw(out);
        }
        // Les vecteurs isolés sont des erreurs : la médiane des voisins les efface.
        Target last = motion[levels - 1];
        GLES30.glUseProgram(smooth);
        bind(smooth, "source", 0, GLES30.GL_TEXTURE_2D, last.texture);
        uniform(smooth, "texel", 1f / last.width, 1f / last.height);
        draw(field);
        // Un seul point qui dit « les deux images n'ont rien à voir » : changement de plan.
        GLES30.glUseProgram(cut);
        bind(cut, "source", 0, GLES30.GL_TEXTURE_2D, last.texture);
        draw(broken);
        pairA = a;
        pairB = b;
    }

    /** « out » : où dessiner ; nul pour l'écran. */
    private void compose(int a, int b, float phase, Target out) {
        // Les vecteurs sont comptés en points de la grille la plus fine réellement calculée.
        Target unit = motion[levels - 1];
        GLES30.glUseProgram(warp);
        bind(warp, "first", 0, GLES30.GL_TEXTURE_2D, frames[a].texture);
        bind(warp, "second", 1, GLES30.GL_TEXTURE_2D, frames[b].texture);
        bind(warp, "field", 2, GLES30.GL_TEXTURE_2D, field.texture);
        bind(warp, "broken", 3, GLES30.GL_TEXTURE_2D, broken.texture);
        uniform(warp, "grid", 1f / unit.width, 1f / unit.height);
        GLES30.glUniform1f(GLES30.glGetUniformLocation(warp, "phase"), phase);
        if (out == null) screen();
        else draw(out);
    }

    /** Dessine sur l'écran, en gardant les proportions du film (ou en le remplissant si on a zoomé). */
    private void screen() {
        int sw = surfaceWidth, sh = surfaceHeight;
        if (sw <= 0 || sh <= 0) return;
        GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, 0);
        GLES30.glViewport(0, 0, sw, sh);
        GLES30.glClearColor(0, 0, 0, 1);
        GLES30.glClear(GLES30.GL_COLOR_BUFFER_BIT);
        float fit = zoom ? Math.max(sw / (float) videoWidth, sh / (float) videoHeight) : Math.min(sw / (float) videoWidth, sh / (float) videoHeight);
        int w = Math.round(videoWidth * fit), h = Math.round(videoHeight * fit);
        GLES30.glViewport((sw - w) / 2, (sh - h) / 2, w, h);
        quad();
    }

    /* ---------- Le rythme de l'écran ---------- */

    @Override
    public void doFrame(long now) {
        if (stopped) return;
        Choreographer.getInstance().postFrameCallback(this);
        if (!measure(now) || ++vsync % divisor != 0 || count == 0) return;
        try {
            // L'image sera visible dans deux rafraîchissements environ.
            long shown = now + 2 * period;
            long wanted = shown - DELAY;
            int a = -1, b = -1;
            for (int k = 0; k < count; k++) {
                int i = (newest - k + FRAMES) % FRAMES;
                if (stamps[i] <= wanted) {
                    a = i;
                    break;
                }
                b = i;
            }
            if (a < 0) a = b;
            if (a < 0) return;
            float phase = b >= 0 && b != a ? (wanted - stamps[a]) / (float) (stamps[b] - stamps[a]) : 0;
            boolean between = b >= 0 && b != a && stamps[b] - stamps[a] < 90_000_000L && stamps[b] - stamps[a] > 28_000_000L;
            if (between && phase > 0.08f && phase < 0.92f) {
                lastStill = 0;
                estimate(a, b);
                compose(a, b, phase, null);
            } else {
                // Image d'origine telle quelle (aussi en pause, ou pour un film déjà à 50 ou 60 images).
                int i = b >= 0 && phase >= 0.92f ? b : a;
                // Image fixe déjà à l'écran (pause) : rien à redessiner.
                long still = stamps[i] * 31 + surfaceWidth * 7L + surfaceHeight + (zoom ? 1 : 0);
                if (still == lastStill) return;
                lastStill = still;
                GLES30.glUseProgram(warp);
                bind(warp, "first", 0, GLES30.GL_TEXTURE_2D, frames[i].texture);
                bind(warp, "second", 1, GLES30.GL_TEXTURE_2D, frames[i].texture);
                GLES30.glUniform1f(GLES30.glGetUniformLocation(warp, "phase"), 0f);
                uniform(warp, "grid", 0, 0);
                screen();
            }
            EGLExt.eglPresentationTimeANDROID(display, window, shown);
            if (!EGL14.eglSwapBuffers(display, window)) {
                giveUp("Les images fluides se sont arrêtées.");
                return;
            }
            watch(now, System.nanoTime() - now > period * divisor);
        } catch (RuntimeException e) {
            Log.w("bostream", "images fluides : " + e.getMessage());
            giveUp("Les images fluides se sont arrêtées.");
        }
    }

    /** Suit la fréquence réelle de l'écran et choisit un diviseur qui donne 40 à 48 images par seconde. */
    private boolean measure(long now) {
        long step = now - last;
        last = now;
        if (step <= 0 || step > 45_000_000L) return true;
        // Un rafraîchissement sauté compte double : on ne retient que les pas voisins de la moyenne, sauf au début.
        if (samples < 20 || Math.abs(step - period) < period / 5) {
            period += (step - period) / (samples < 20 ? 4 : 20);
            if (wrong > 0) wrong--;
        } else if (++wrong > 90) {
            // La fréquence a changé pour de bon : on remesure.
            samples = 0;
            wrong = 0;
        }
        if (++samples < 30) return true;
        double hz = 1e9 / period;
        int fit = Math.max(1, (int) Math.round(hz / 43));
        double fps = hz / fit;
        if (trial) return true;
        if (fps < 38 || fps > 50) {
            if (samples > 180) giveUp("L'écran reste à " + Math.round(hz) + " Hz : les images fluides y saccaderaient.");
            // En attendant, on dessine à chaque rafraîchissement : l'image ne se fige pas.
            divisor = 1;
            return true;
        }
        divisor = fit;
        return true;
    }

    /** Si le téléphone rate trop d'images, on allège, puis on abandonne. */
    private void watch(long now, boolean missed) {
        if (watchStart == 0 || now - watchStart > 2_500_000_000L) {
            // Une interruption (pause, retour d'arrière-plan) : on recommence à compter.
            watchStart = now;
            made = late = 0;
        }
        made++;
        if (missed) late++;
        if (now - watchStart < 2_000_000_000L) return;
        if (late * 5 > made) {
            calm = 0;
            strikes++;
            if (levels > 2 && strikes < 2) {
                levels = 2;
                pairA = pairB = -1;
            } else if (strikes >= 2) {
                giveUp("Images fluides coupées : le téléphone ne suivait plus.");
            }
        } else if (++calm >= 5) {
            // Dix secondes sans problème : les anciens écarts sont oubliés.
            strikes = 0;
        }
        watchStart = 0;
    }

    /* ---------- Outils ---------- */

    private static final class Target {
        final int texture, frame, width, height;

        Target(int width, int height, int filter) {
            this.width = width;
            this.height = height;
            int[] id = new int[1];
            GLES30.glGenTextures(1, id, 0);
            texture = id[0];
            GLES30.glBindTexture(GLES30.GL_TEXTURE_2D, texture);
            GLES30.glTexImage2D(GLES30.GL_TEXTURE_2D, 0, GLES30.GL_RGBA8, width, height, 0, GLES30.GL_RGBA, GLES30.GL_UNSIGNED_BYTE, null);
            GLES30.glTexParameteri(GLES30.GL_TEXTURE_2D, GLES30.GL_TEXTURE_MIN_FILTER, filter);
            GLES30.glTexParameteri(GLES30.GL_TEXTURE_2D, GLES30.GL_TEXTURE_MAG_FILTER, filter);
            GLES30.glTexParameteri(GLES30.GL_TEXTURE_2D, GLES30.GL_TEXTURE_WRAP_S, GLES30.GL_CLAMP_TO_EDGE);
            GLES30.glTexParameteri(GLES30.GL_TEXTURE_2D, GLES30.GL_TEXTURE_WRAP_T, GLES30.GL_CLAMP_TO_EDGE);
            GLES30.glGenFramebuffers(1, id, 0);
            frame = id[0];
            GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, frame);
            GLES30.glFramebufferTexture2D(GLES30.GL_FRAMEBUFFER, GLES30.GL_COLOR_ATTACHMENT0, GLES30.GL_TEXTURE_2D, texture, 0);
            check(GLES30.glCheckFramebufferStatus(GLES30.GL_FRAMEBUFFER) == GLES30.GL_FRAMEBUFFER_COMPLETE, "framebuffer");
        }

        void free() {
            GLES30.glDeleteFramebuffers(1, new int[]{frame}, 0);
            GLES30.glDeleteTextures(1, new int[]{texture}, 0);
        }
    }

    private void draw(Target target) {
        GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, target.frame);
        GLES30.glViewport(0, 0, target.width, target.height);
        quad();
    }

    private void quad() {
        GLES30.glEnableVertexAttribArray(0);
        GLES30.glVertexAttribPointer(0, 2, GLES30.GL_FLOAT, false, 0, quad);
        GLES30.glDrawArrays(GLES30.GL_TRIANGLE_STRIP, 0, 4);
    }

    private static void bind(int program, String name, int unit, int kind, int texture) {
        GLES30.glActiveTexture(GLES30.GL_TEXTURE0 + unit);
        GLES30.glBindTexture(kind, texture);
        GLES30.glUniform1i(GLES30.glGetUniformLocation(program, name), unit);
    }

    private static void uniform(int program, String name, float x, float y) {
        GLES30.glUniform2f(GLES30.glGetUniformLocation(program, name), x, y);
    }

    private static void check(boolean ok, String what) {
        if (!ok) throw new IllegalStateException(what + " a échoué");
    }

    private static int shader(int kind, String code) {
        int id = GLES30.glCreateShader(kind);
        GLES30.glShaderSource(id, code);
        GLES30.glCompileShader(id);
        int[] ok = new int[1];
        GLES30.glGetShaderiv(id, GLES30.GL_COMPILE_STATUS, ok, 0);
        check(ok[0] != 0, "shader : " + GLES30.glGetShaderInfoLog(id));
        return id;
    }

    private static int program(String fragment) {
        int id = GLES30.glCreateProgram();
        GLES30.glAttachShader(id, shader(GLES30.GL_VERTEX_SHADER, VERTEX));
        GLES30.glAttachShader(id, shader(GLES30.GL_FRAGMENT_SHADER, fragment));
        GLES30.glBindAttribLocation(id, 0, "corner");
        GLES30.glLinkProgram(id);
        int[] ok = new int[1];
        GLES30.glGetProgramiv(id, GLES30.GL_LINK_STATUS, ok, 0);
        check(ok[0] != 0, "programme : " + GLES30.glGetProgramInfoLog(id));
        return id;
    }

    /* ---------- Ce que fait la puce graphique ---------- */

    private static final String VERTEX = "#version 300 es\n"
            + "in vec2 corner; out vec2 uv;\n"
            + "void main() { uv = corner * 0.5 + 0.5; gl_Position = vec4(corner, 0.0, 1.0); }\n";

    private static final String COPY = "#version 300 es\n"
            + "#extension GL_OES_EGL_image_external_essl3 : require\n"
            + "precision highp float;\n"
            + "uniform samplerExternalOES source; uniform mat4 matrix; in vec2 uv; out vec4 color;\n"
            + "void main() { color = texture(source, (matrix * vec4(uv, 0.0, 1.0)).xy); }\n";

    /** Réduit de moitié (ou plus) en moyennant, et passe en gris. */
    private static final String LUMA = "#version 300 es\n"
            + "precision highp float;\n"
            + "uniform sampler2D source; uniform vec2 texel; in vec2 uv; out vec4 color;\n"
            + "void main() {\n"
            + "  vec3 c = texture(source, uv + texel * vec2(-0.5, -0.5)).rgb + texture(source, uv + texel * vec2(0.5, -0.5)).rgb\n"
            + "         + texture(source, uv + texel * vec2(-0.5, 0.5)).rgb + texture(source, uv + texel * vec2(0.5, 0.5)).rgb;\n"
            + "  color = vec4(vec3(dot(c * 0.25, vec3(0.299, 0.587, 0.114))), 1.0);\n"
            + "}\n";

    /**
     * Pour chaque point de l'image à inventer (à mi-chemin), le déplacement v tel que la première image en
     * x - v/2 ressemble à la seconde en x + v/2. Un vecteur est rangé sur 8 bits au demi-point près : 2v + 128, en
     * points de sa propre grille. Les 9 points comparés sont écartés pour voir large sans coûter plus.
     */
    private static final String SEARCH = "#version 300 es\n"
            + "precision highp float;\n"
            + "uniform sampler2D first, second, coarse; uniform vec2 texel; uniform int seeded, reach;\n"
            + "in vec2 uv; out vec4 color;\n"
            + "float cost(vec2 v) {\n"
            + "  vec2 h = v * texel * 0.5; float sum = 0.0;\n"
            + "  for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {\n"
            + "    vec2 p = uv + vec2(x, y) * texel * 2.5;\n"
            + "    sum += abs(texture(first, p - h).r - texture(second, p + h).r);\n"
            + "  }\n"
            + "  return sum;\n"
            + "}\n"
            + "vec2 read(vec2 at) { return floor(texture(coarse, at).rg * 255.0 - 127.5); }\n"  // en points de la grille deux fois plus fine
            + "void main() {\n"
            + "  vec2 base = seeded == 1 ? read(uv) : vec2(0.0);\n"
            + "  vec2 best = vec2(0.0); float low = cost(best) - 0.030;\n"   // l'immobile gagne les égalités
            + "  if (seeded == 1) {\n"
            + "    for (int i = 0; i < 4; i++) {\n"
            + "      vec2 near = i == 0 ? vec2(2.0, 0.0) : i == 1 ? vec2(-2.0, 0.0) : i == 2 ? vec2(0.0, 2.0) : vec2(0.0, -2.0);\n"
            + "      vec2 v = read(uv + near * texel); float c = cost(v) + 0.004; if (c < low) { low = c; best = v; }\n"
            + "    }\n"
            + "  }\n"
            + "  for (int y = -reach; y <= reach; y++) for (int x = -reach; x <= reach; x++) {\n"
            + "    vec2 v = base + vec2(x, y); float c = cost(v) + 0.008 * length(v - base);\n"
            + "    if (c < low) { low = c; best = v; }\n"
            + "  }\n"
            // Puis au demi-point autour du meilleur.
            + "  vec2 whole = best;\n"
            + "  for (int i = 0; i < 4; i++) {\n"
            + "    vec2 v = whole + (i == 0 ? vec2(0.5, 0.0) : i == 1 ? vec2(-0.5, 0.0) : i == 2 ? vec2(0.0, 0.5) : vec2(0.0, -0.5));\n"
            + "    float c = cost(v) + 0.008 * length(v - base); if (c < low) { low = c; best = v; }\n"
            + "  }\n"
            + "  color = vec4((clamp(best * 2.0, -127.0, 127.0) + 128.0) / 255.0, clamp(low / 9.0, 0.0, 1.0), 1.0);\n"
            + "}\n";

    private static final String SMOOTH = "#version 300 es\n"
            + "precision highp float;\n"
            + "uniform sampler2D source; uniform vec2 texel; in vec2 uv; out vec4 color;\n"
            + "void main() {\n"
            + "  vec2 v[9]; int n = 0;\n"
            + "  for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) v[n++] = texture(source, uv + vec2(x, y) * texel).rg;\n"
            + "  float best = 1e9; vec2 pick = v[4];\n"
            + "  for (int i = 0; i < 9; i++) { float s = 0.0; for (int j = 0; j < 9; j++) s += abs(v[i].x - v[j].x) + abs(v[i].y - v[j].y);\n"
            + "    if (s < best) { best = s; pick = v[i]; } }\n"
            + "  color = vec4(pick, 0.0, 1.0);\n"
            + "}\n";

    private static final String WARP = "#version 300 es\n"
            + "precision highp float;\n"
            + "uniform sampler2D first, second, field, broken; uniform vec2 grid; uniform float phase;\n"
            + "in vec2 uv; out vec4 color;\n"
            + "void main() {\n"
            + "  if (phase <= 0.0) { color = texture(first, uv); return; }\n"
            // Changement de plan : l'image d'origine la plus proche, jamais deux plans superposés.
            + "  if (texture(broken, vec2(0.5)).r > 0.35) { color = phase < 0.5 ? texture(first, uv) : texture(second, uv); return; }\n"
            + "  vec2 v = (texture(field, uv).rg * 255.0 - 128.0) * 0.5 * grid;\n"
            + "  vec3 a = texture(first, uv - v * phase).rgb;\n"
            + "  vec3 b = texture(second, uv + v * (1.0 - phase)).rgb;\n"
            + "  float apart = dot(abs(a - b), vec3(0.333));\n"
            + "  vec3 moved = mix(a, b, phase);\n"
            // Là où le mouvement trouvé ne tient pas, un simple fondu se voit moins qu'un morceau déplacé à tort.
            + "  vec3 plain = mix(texture(first, uv).rgb, texture(second, uv).rgb, phase);\n"
            + "  color = vec4(mix(moved, plain, smoothstep(0.16, 0.40, apart)), 1.0);\n"
            + "}\n";

    /** La part des endroits où même le meilleur déplacement ne ressemble à rien. */
    private static final String CUT = "#version 300 es\n"
            + "precision highp float;\n"
            + "uniform sampler2D source; out vec4 color;\n"
            + "void main() {\n"
            + "  float lost = 0.0;\n"
            + "  for (int y = 0; y < 8; y++) for (int x = 0; x < 8; x++) lost += step(0.09, texture(source, (vec2(x, y) + 0.5) / 8.0).b);\n"
            + "  color = vec4(vec3(lost / 64.0), 1.0);\n"
            + "}\n";
}
