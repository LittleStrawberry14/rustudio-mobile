package com.rustudio.app;

import android.app.Dialog;
import android.app.NativeActivity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.database.Cursor;
import android.graphics.Color;
import android.graphics.Insets;
import android.graphics.Rect;
import android.graphics.drawable.ColorDrawable;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.os.VibratorManager;
import android.provider.OpenableColumns;
import android.text.InputType;
import android.view.DisplayCutout;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewTreeObserver;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsAnimation;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import android.view.inputmethod.TextAttribute;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

public class RustudioActivity extends NativeActivity {
    private static final int REQ_SAF_OPEN = 4101;
    private static final int REQ_SAF_SAVE = 4102;

    static {
        System.loadLibrary("c++_shared");
        System.loadLibrary("rustudio_android");
    }

    private static native void nativeOnImeText(String text);
    private static native void nativeOnImeKey(int keyCode);
    private static native void nativeOnImeHeight(int heightPx);
    private static native void nativeOnSafeInsets(int left, int top, int right, int bottom);
    private static native boolean nativeOnBackPressed();
    private static native void nativeOnTrimMemory(int level);
    private static native void nativeOnSafResult(int reqCode, String path);
    private static native void nativeOnLifecyclePaused(boolean paused);

    private ImeProxyView imeView;
    private Dialog imeDialog;
    private OnBackInvokedCallback backCallback;
    private ViewTreeObserver.OnGlobalLayoutListener layoutListener;
    private int lastImeHeightPx = -1;

    /**
     * Tiny transparent EditText overlay that bridges Android's InputMethodManager
     * directly into Rust/egui without disturbing NativeActivity's ANativeWindow.
     * Subclassing EditText ensures OEM ROMs (MIUI/HyperOS, OneUI, ColorOS)
     * always recognize it as an editable target when showing the soft keyboard.
     */
    private static final class ImeProxyView extends EditText {
        private int composingCodePoints = 0;

        ImeProxyView(Context context) {
            super(context);
            setFocusable(true);
            setFocusableInTouchMode(true);
            setBackground(null);
            setCursorVisible(false);
            setTextColor(0);
            setHighlightColor(0);
            setPadding(0, 0, 0, 0);
            setSingleLine(false);
            setAlpha(0.01f);
            setInputType(
                InputType.TYPE_CLASS_TEXT
                    | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
                    | InputType.TYPE_TEXT_FLAG_MULTI_LINE
            );
            setImeOptions(
                EditorInfo.IME_FLAG_NO_FULLSCREEN
                    | EditorInfo.IME_FLAG_NO_EXTRACT_UI
                    | EditorInfo.IME_FLAG_NO_ENTER_ACTION
            );
        }

        void resetComposing() {
            composingCodePoints = 0;
        }

        @Override
        public boolean onCheckIsTextEditor() {
            return true;
        }

        @Override
        public boolean onTouchEvent(MotionEvent event) {
            // Never intercept touches at (0, 0); NativeActivity handles all touch input.
            return false;
        }

        @Override
        public InputConnection onCreateInputConnection(EditorInfo outAttrs) {
            outAttrs.inputType = InputType.TYPE_CLASS_TEXT
                | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
                | InputType.TYPE_TEXT_FLAG_MULTI_LINE;
            outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN
                | EditorInfo.IME_FLAG_NO_EXTRACT_UI
                | EditorInfo.IME_FLAG_NO_ENTER_ACTION;
            composingCodePoints = 0;
            return new BaseInputConnection(this, false) {
                private void clearComposing() {
                    for (int i = 0; i < composingCodePoints; i++) {
                        nativeOnImeKey(KeyEvent.KEYCODE_DEL);
                    }
                    composingCodePoints = 0;
                }

                @Override
                public boolean setComposingText(CharSequence text, int newCursorPosition) {
                    clearComposing();
                    if (text != null && text.length() > 0) {
                        String s = text.toString();
                        composingCodePoints = Character.codePointCount(s, 0, s.length());
                        nativeOnImeText(s);
                    }
                    return true;
                }

                @Override
                public boolean finishComposingText() {
                    composingCodePoints = 0;
                    return true;
                }

                @Override
                public boolean commitText(CharSequence text, int newCursorPosition) {
                    clearComposing();
                    if (text != null && text.length() > 0) {
                        nativeOnImeText(text.toString());
                    }
                    return true;
                }

                @Override
                public boolean performEditorAction(int editorAction) {
                    composingCodePoints = 0;
                    nativeOnImeKey(KeyEvent.KEYCODE_ENTER);
                    return true;
                }

                @Override
                public boolean deleteSurroundingText(int beforeLength, int afterLength) {
                    composingCodePoints = Math.max(0, composingCodePoints - beforeLength);
                    for (int i = 0; i < beforeLength; i++) {
                        nativeOnImeKey(KeyEvent.KEYCODE_DEL);
                    }
                    return true;
                }

                @Override
                public boolean deleteSurroundingTextInCodePoints(int beforeLength, int afterLength) {
                    return deleteSurroundingText(beforeLength, afterLength);
                }

                @Override
                public boolean replaceText(
                    int start,
                    int end,
                    CharSequence text,
                    int newCursorPosition,
                    TextAttribute textAttribute
                ) {
                    clearComposing();
                    int del = Math.max(0, end - start);
                    for (int i = 0; i < del; i++) {
                        nativeOnImeKey(KeyEvent.KEYCODE_DEL);
                    }
                    if (text != null && text.length() > 0) {
                        nativeOnImeText(text.toString());
                    }
                    return true;
                }

                @Override
                @SuppressWarnings("deprecation")
                public boolean sendKeyEvent(KeyEvent event) {
                    if (event == null) {
                        return super.sendKeyEvent(event);
                    }
                    if (event.getAction() == KeyEvent.ACTION_MULTIPLE) {
                        String chars = event.getCharacters();
                        if (chars != null && !chars.isEmpty()) {
                            clearComposing();
                            nativeOnImeText(chars);
                            return true;
                        }
                    }
                    if (event.getAction() == KeyEvent.ACTION_DOWN) {
                        int code = event.getKeyCode();
                        if (code == KeyEvent.KEYCODE_DEL) {
                            if (composingCodePoints > 0) {
                                composingCodePoints--;
                            }
                            nativeOnImeKey(code);
                            return true;
                        }
                        if (code == KeyEvent.KEYCODE_ENTER
                            || code == KeyEvent.KEYCODE_NUMPAD_ENTER
                            || code == KeyEvent.KEYCODE_TAB
                            || code == KeyEvent.KEYCODE_ESCAPE
                            || code == KeyEvent.KEYCODE_DPAD_LEFT
                            || code == KeyEvent.KEYCODE_DPAD_RIGHT
                            || code == KeyEvent.KEYCODE_DPAD_UP
                            || code == KeyEvent.KEYCODE_DPAD_DOWN) {
                            composingCodePoints = 0;
                            nativeOnImeKey(code);
                            return true;
                        }
                        int ch = event.getUnicodeChar();
                        if (ch > 0 && !Character.isISOControl(ch)) {
                            composingCodePoints = 0;
                            nativeOnImeText(new String(Character.toChars(ch)));
                            return true;
                        }
                    }
                    return super.sendKeyEvent(event);
                }
            };
        }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            WindowManager.LayoutParams lp = getWindow().getAttributes();
            lp.layoutInDisplayCutoutMode =
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
            getWindow().setAttributes(lp);
        }

        // Create the EditText IME proxy; hosted inside a non-modal transparent
        // Dialog window above NativeActivity's takeSurface() Vulkan layer so
        // OEM ROMs (MIUI/HyperOS, OneUI, ColorOS) always render the soft
        // keyboard on top of the 3D surface while passing all touches through.
        imeView = new ImeProxyView(this);

        View decor = getWindow().getDecorView();
        decor.setOnApplyWindowInsetsListener((v, insets) -> {
            reportInsets(insets);
            return v.onApplyWindowInsets(insets);
        });
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            decor.setWindowInsetsAnimationCallback(
                new WindowInsetsAnimation.Callback(
                    WindowInsetsAnimation.Callback.DISPATCH_MODE_CONTINUE_ON_SUBTREE
                ) {
                    @Override
                    public WindowInsets onProgress(
                        WindowInsets insets,
                        List<WindowInsetsAnimation> runningAnimations
                    ) {
                        reportInsets(insets);
                        return insets;
                    }

                    @Override
                    public void onEnd(WindowInsetsAnimation animation) {
                        pollImeHeight();
                    }
                }
            );
        }
        layoutListener = this::pollImeHeight;
        decor.getViewTreeObserver().addOnGlobalLayoutListener(layoutListener);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            backCallback = () -> {
                if (!nativeOnBackPressed()) {
                    moveTaskToBack(true);
                }
            };
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                backCallback
            );
        }

        applyImmersiveMode();
    }

    @Override
    protected void onDestroy() {
        dismissImeDialog();
        View decor = getWindow() != null ? getWindow().getDecorView() : null;
        if (decor != null && layoutListener != null) {
            decor.getViewTreeObserver().removeOnGlobalLayoutListener(layoutListener);
            layoutListener = null;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && backCallback != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(backCallback);
        }
        super.onDestroy();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus) {
            applyImmersiveMode();
            View decor = getWindow().getDecorView();
            if (decor != null) {
                WindowInsets insets = decor.getRootWindowInsets();
                if (insets != null) {
                    reportInsets(insets);
                }
            }
        }
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (!nativeOnBackPressed()) {
            moveTaskToBack(true);
        }
    }

    @Override
    protected void onPause() {
        dismissImeDialog();
        nativeOnLifecyclePaused(true);
        super.onPause();
    }

    @Override
    protected void onResume() {
        super.onResume();
        nativeOnLifecyclePaused(false);
    }

    @Override
    public void onTrimMemory(int level) {
        super.onTrimMemory(level);
        nativeOnTrimMemory(level);
    }

    private int measureVisibleFrameImeHeight(View decor) {
        if (decor == null) return 0;
        int total = decor.getHeight();
        if (total <= 0) return 0;
        Rect vis = new Rect();
        decor.getWindowVisibleDisplayFrame(vis);
        int diff = total - vis.bottom;
        return diff > (total / 7) ? diff : 0;
    }

    private void reportImeHeight(int heightPx) {
        int clamped = Math.max(0, heightPx);
        if (clamped != lastImeHeightPx) {
            lastImeHeightPx = clamped;
            nativeOnImeHeight(clamped);
        }
    }

    private void pollImeHeight() {
        View activityDecor = getWindow() != null ? getWindow().getDecorView() : null;
        View dialogDecor = (imeDialog != null && imeDialog.isShowing() && imeDialog.getWindow() != null)
            ? imeDialog.getWindow().getDecorView()
            : null;
        int imeHeight = 0;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            if (dialogDecor != null) {
                WindowInsets insets = dialogDecor.getRootWindowInsets();
                if (insets != null && insets.isVisible(WindowInsets.Type.ime())) {
                    imeHeight = Math.max(imeHeight, insets.getInsets(WindowInsets.Type.ime()).bottom);
                }
            }
            if (activityDecor != null) {
                WindowInsets insets = activityDecor.getRootWindowInsets();
                if (insets != null && insets.isVisible(WindowInsets.Type.ime())) {
                    imeHeight = Math.max(imeHeight, insets.getInsets(WindowInsets.Type.ime()).bottom);
                }
            }
        } else if (activityDecor != null) {
            imeHeight = measureVisibleFrameImeHeight(activityDecor);
        }
        reportImeHeight(imeHeight);
    }

    private void reportInsets(WindowInsets insets) {
        int left = 0, top = 0, right = 0, bottom = 0;
        int imeHeight = 0;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Insets cutout = insets.getInsets(WindowInsets.Type.displayCutout());
            left = cutout.left;
            top = cutout.top;
            right = cutout.right;
            bottom = cutout.bottom;
            if (insets.isVisible(WindowInsets.Type.ime())) {
                imeHeight = insets.getInsets(WindowInsets.Type.ime()).bottom;
            }
        } else {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                DisplayCutout dc = insets.getDisplayCutout();
                if (dc != null) {
                    left = dc.getSafeInsetLeft();
                    top = dc.getSafeInsetTop();
                    right = dc.getSafeInsetRight();
                    bottom = dc.getSafeInsetBottom();
                }
            }
            View decor = getWindow() != null ? getWindow().getDecorView() : null;
            imeHeight = measureVisibleFrameImeHeight(decor);
        }
        nativeOnSafeInsets(left, top, right, bottom);
        reportImeHeight(imeHeight);
    }

    @SuppressWarnings("deprecation")
    private void applyImmersiveMode() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            getWindow().setDecorFitsSystemWindows(false);
            WindowInsetsController controller = getWindow().getInsetsController();
            if (controller != null) {
                controller.hide(WindowInsets.Type.statusBars() | WindowInsets.Type.navigationBars());
                controller.setSystemBarsBehavior(
                    WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                );
            }
        } else {
            View decor = getWindow().getDecorView();
            decor.setSystemUiVisibility(
                View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                    | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                    | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                    | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                    | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                    | View.SYSTEM_UI_FLAG_FULLSCREEN
            );
        }
    }

    private void ensureImeDialog() {
        if (isFinishing() || isDestroyed() || imeView == null) return;
        if (imeDialog != null && imeDialog.isShowing()) return;
        try {
            if (imeView.getParent() instanceof ViewGroup) {
                ((ViewGroup) imeView.getParent()).removeView(imeView);
            }
            Dialog d = new Dialog(this, android.R.style.Theme_Translucent_NoTitleBar);
            d.requestWindowFeature(Window.FEATURE_NO_TITLE);
            d.setContentView(imeView, new ViewGroup.LayoutParams(1, 1));
            d.setCanceledOnTouchOutside(false);
            d.setCancelable(true);
            d.setOnDismissListener(dialog -> {
                if (imeView != null) {
                    imeView.resetComposing();
                }
                reportImeHeight(0);
                applyImmersiveMode();
            });
            Window w = d.getWindow();
            if (w != null) {
                w.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
                w.clearFlags(
                    WindowManager.LayoutParams.FLAG_DIM_BEHIND
                        | WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                        | WindowManager.LayoutParams.FLAG_ALT_FOCUSABLE_IM
                );
                w.addFlags(WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL);
                WindowManager.LayoutParams lp = w.getAttributes();
                lp.width = 1;
                lp.height = 1;
                lp.x = 0;
                lp.y = 0;
                lp.gravity = Gravity.TOP | Gravity.START;
                lp.dimAmount = 0.0f;
                lp.softInputMode = WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE
                    | WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING;
                w.setAttributes(lp);
                View dDecor = w.getDecorView();
                if (dDecor != null) {
                    dDecor.setOnApplyWindowInsetsListener((v, insets) -> {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                            int h = insets.isVisible(WindowInsets.Type.ime())
                                ? insets.getInsets(WindowInsets.Type.ime()).bottom
                                : 0;
                            reportImeHeight(h);
                        }
                        return v.onApplyWindowInsets(insets);
                    });
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                        dDecor.setWindowInsetsAnimationCallback(
                            new WindowInsetsAnimation.Callback(
                                WindowInsetsAnimation.Callback.DISPATCH_MODE_CONTINUE_ON_SUBTREE
                            ) {
                                @Override
                                public WindowInsets onProgress(
                                    WindowInsets insets,
                                    List<WindowInsetsAnimation> runningAnimations
                                ) {
                                    int h = insets.isVisible(WindowInsets.Type.ime())
                                        ? insets.getInsets(WindowInsets.Type.ime()).bottom
                                        : 0;
                                    reportImeHeight(h);
                                    return insets;
                                }

                                @Override
                                public void onEnd(WindowInsetsAnimation animation) {
                                    pollImeHeight();
                                }
                            }
                        );
                    }
                }
            }
            d.show();
            imeDialog = d;
        } catch (Throwable ignored) {
        }
    }

    private void dismissImeDialog() {
        if (imeDialog != null) {
            try {
                if (imeDialog.isShowing()) {
                    imeDialog.dismiss();
                }
            } catch (Throwable ignored) {
            }
            imeDialog = null;
        }
    }

    @SuppressWarnings("deprecation")
    private void triggerImeShowNow() {
        if (imeView == null || imeDialog == null || !imeDialog.isShowing()) return;
        imeView.setFocusable(true);
        imeView.setFocusableInTouchMode(true);
        imeView.requestFocus();
        InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
        if (imm != null) {
            imm.restartInput(imeView);
            boolean shown = imm.showSoftInput(imeView, 0);
            if (!shown) {
                imm.showSoftInput(imeView, InputMethodManager.SHOW_FORCED);
            }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            WindowInsetsController wic = imeView.getWindowInsetsController();
            if (wic != null) {
                wic.show(WindowInsets.Type.ime());
            }
        }
    }

    public void showSoftKeyboard() {
        runOnUiThread(() -> {
            if (imeView == null || isFinishing() || isDestroyed()) return;
            imeView.resetComposing();
            ensureImeDialog();
            triggerImeShowNow();
            imeView.postDelayed(this::triggerImeShowNow, 80);
            imeView.postDelayed(this::triggerImeShowNow, 220);
            View decor = getWindow() != null ? getWindow().getDecorView() : null;
            if (decor != null) {
                decor.postDelayed(this::pollImeHeight, 180);
                decor.postDelayed(this::pollImeHeight, 420);
            }
        });
    }

    public void hideSoftKeyboard() {
        runOnUiThread(() -> {
            if (imeView != null) {
                imeView.resetComposing();
            }
            InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
            View target = imeView != null ? imeView : getWindow().getDecorView();
            if (imm != null && target != null && target.getWindowToken() != null) {
                imm.hideSoftInputFromWindow(target.getWindowToken(), 0);
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && imeView != null) {
                WindowInsetsController wic = imeView.getWindowInsetsController();
                if (wic != null) {
                    wic.hide(WindowInsets.Type.ime());
                }
            }
            dismissImeDialog();
            applyImmersiveMode();
            View decor = getWindow() != null ? getWindow().getDecorView() : null;
            if (decor != null) {
                decor.postDelayed(this::pollImeHeight, 180);
            }
        });
    }

    public void setOrientationMode(int mode) {
        runOnUiThread(() -> {
            int req = ActivityInfo.SCREEN_ORIENTATION_FULL_USER;
            if (mode == 1) {
                req = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE;
            } else if (mode == 2) {
                req = ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT;
            }
            setRequestedOrientation(req);
        });
    }

    public void setClipboardText(String text) {
        runOnUiThread(() -> {
            ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm != null) {
                cm.setPrimaryClip(ClipData.newPlainText("RusTudio", text != null ? text : ""));
            }
        });
    }

    public String getClipboardText() {
        AtomicReference<String> out = new AtomicReference<>("");
        CountDownLatch latch = new CountDownLatch(1);
        runOnUiThread(() -> {
            try {
                ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null && cm.hasPrimaryClip()) {
                    ClipData clip = cm.getPrimaryClip();
                    if (clip != null && clip.getItemCount() > 0) {
                        CharSequence cs = clip.getItemAt(0).coerceToText(this);
                        if (cs != null) {
                            out.set(cs.toString());
                        }
                    }
                }
            } catch (Throwable ignored) {
            } finally {
                latch.countDown();
            }
        });
        try {
            latch.await(250, TimeUnit.MILLISECONDS);
        } catch (InterruptedException ignored) {
        }
        return out.get();
    }

    public void openDocumentPicker() {
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("*/*");
            try {
                startActivityForResult(intent, REQ_SAF_OPEN);
            } catch (Throwable ignored) {
                nativeOnSafResult(REQ_SAF_OPEN, "");
            }
        });
    }

    public void openUrl(String url) {
        if (url == null || url.isEmpty()) return;
        runOnUiThread(() -> {
            try {
                Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(url));
                intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                startActivity(intent);
            } catch (Throwable ignored) {
            }
        });
    }

    @SuppressWarnings("deprecation")
    public void performHaptic(int kind) {
        try {
            Vibrator vib;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                VibratorManager vm = (VibratorManager) getSystemService(Context.VIBRATOR_MANAGER_SERVICE);
                vib = vm != null ? vm.getDefaultVibrator() : null;
            } else {
                vib = (Vibrator) getSystemService(Context.VIBRATOR_SERVICE);
            }
            if (vib == null || !vib.hasVibrator()) {
                return;
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                int effect;
                if (kind == 0) {
                    effect = VibrationEffect.EFFECT_TICK;
                } else if (kind == 2) {
                    effect = VibrationEffect.EFFECT_HEAVY_CLICK;
                } else if (kind == 3) {
                    effect = VibrationEffect.EFFECT_DOUBLE_CLICK;
                } else {
                    effect = VibrationEffect.EFFECT_CLICK;
                }
                vib.vibrate(VibrationEffect.createPredefined(effect));
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                long ms = kind == 0 ? 10L : (kind == 2 ? 28L : 16L);
                int amp = kind == 0 ? 70 : (kind == 2 ? 210 : 140);
                vib.vibrate(VibrationEffect.createOneShot(ms, amp));
            }
        } catch (Throwable ignored) {
        }
    }

    public void shareText(String title, String text) {
        if (text == null || text.isEmpty()) return;
        runOnUiThread(() -> {
            try {
                Intent send = new Intent(Intent.ACTION_SEND);
                send.setType("text/plain");
                if (title != null && !title.isEmpty()) {
                    send.putExtra(Intent.EXTRA_SUBJECT, title);
                }
                send.putExtra(Intent.EXTRA_TEXT, text);
                Intent chooser = Intent.createChooser(send, title != null && !title.isEmpty() ? title : "Share RusTudio Layout");
                chooser.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                startActivity(chooser);
            } catch (Throwable ignored) {
            }
        });
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_SAF_OPEN) {
            if (resultCode != RESULT_OK || data == null || data.getData() == null) {
                nativeOnSafResult(REQ_SAF_OPEN, "");
                return;
            }
            Uri uri = data.getData();
            String copied = copyUriToPickedCache(uri);
            nativeOnSafResult(REQ_SAF_OPEN, copied != null ? copied : "");
        }
    }

    private String copyUriToPickedCache(Uri uri) {
        String name = "picked_file";
        try (Cursor c = getContentResolver().query(uri, null, null, null, null)) {
            if (c != null && c.moveToFirst()) {
                int idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (idx >= 0) {
                    String n = c.getString(idx);
                    if (n != null && !n.isEmpty()) {
                        name = n.replace('/', '_');
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        File dir = new File(getExternalFilesDir(null) != null ? getExternalFilesDir(null) : getFilesDir(), "Picked");
        if (!dir.exists()) {
            dir.mkdirs();
        }
        File out = new File(dir, name);
        try (InputStream in = getContentResolver().openInputStream(uri);
             FileOutputStream fos = new FileOutputStream(out)) {
            if (in == null) {
                return null;
            }
            byte[] buf = new byte[65536];
            int r;
            while ((r = in.read(buf)) != -1) {
                fos.write(buf, 0, r);
            }
            return out.getAbsolutePath();
        } catch (Throwable ignored) {
            return null;
        }
    }
}
