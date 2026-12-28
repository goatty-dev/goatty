package dev.goatty.mobile.ui.ways

import android.Manifest.permission.CAMERA
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.NotFoundException
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.HybridBinarizer
import dev.goatty.mobile.R
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Code
import dev.goatty.mobile.ui.Empty
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.QuietButton
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import java.util.concurrent.Executors

private fun Context.mayUseCamera() = ContextCompat.checkSelfPermission(this, CAMERA) == PackageManager.PERMISSION_GRANTED

/** What's in the clipboard. [secret]: and nobody else should find it there afterwards. */
fun Context.pasted(secret: Boolean = false): String {
    val board = getSystemService(ClipboardManager::class.java)
    val text = board.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(this)?.toString().orEmpty()
    if (secret && text.isNotEmpty()) board.clearPrimaryClip()
    return text
}

@Composable
fun ScanScreen(state: AppState) {
    val context = LocalContext.current
    val activity = LocalActivity.current
    val camera = remember { context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY) }
    var allowed by remember { mutableStateOf(context.mayUseCamera()) }
    var asked by rememberSaveable { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        allowed = it
        asked = true
    }
    LaunchedEffect(Unit) { if (camera && !allowed && !asked) ask.launch(CAMERA) }
    // Back from the phone's settings.
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { allowed = context.mayUseCamera() }
    ScanPage(
        when {
            !camera -> Sight.NONE
            allowed -> Sight.ON
            asked -> Sight.REFUSED
            else -> Sight.ASKING
        },
        problem,
        onAllow = {
            // Android doesn't ask a third time, but its settings can.
            if (activity != null && !ActivityCompat.shouldShowRequestPermissionRationale(activity, CAMERA)) {
                context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)))
            } else {
                ask.launch(CAMERA)
            }
        },
        onPaste = {
            problem = null
            state.useCode(context.pasted()) { problem = it }
        },
        onBack = { state.back() },
    ) {
        // Not while a code that was found waits for an answer.
        Camera(state.code == null, { problem = "The camera doesn't work right now. Copy the code on the computer and paste it here." }) { text ->
            problem = null
            state.useCode(text, scanned = true) { problem = it }
        }
    }
}

enum class Sight { ON, ASKING, REFUSED, NONE }

@Composable
fun ScanPage(sight: Sight, problem: String? = null, onAllow: () -> Unit = {}, onPaste: () -> Unit = {}, onBack: () -> Unit = {}, picture: @Composable () -> Unit = {}) {
    Page("Scan a code", onBack, bottom = { QuietButton("Paste a code", R.drawable.ic_clipboard_paste, Modifier.fillMaxWidth(), onClick = onPaste) }) {
        when (sight) {
            Sight.ON, Sight.ASKING -> Box(Modifier.fillMaxWidth(), Alignment.Center) {
                Box(Modifier.widthIn(max = 420.dp).fillMaxWidth().aspectRatio(1f).clip(MaterialTheme.shapes.extraLarge).background(goatty.inset.c)) {
                    if (sight == Sight.ON) picture()
                    Box(Modifier.fillMaxSize().padding(44.dp).border(2.dp, Color.White.copy(alpha = 0.7f), MaterialTheme.shapes.large))
                }
            }
            Sight.REFUSED -> Empty(R.drawable.ic_scan_qr_code, "goatty can't use the camera", "It only looks for codes, and only on this page.") {
                QuietButton("Allow the camera", R.drawable.ic_check, onClick = onAllow)
            }
            Sight.NONE -> Empty(R.drawable.ic_scan_qr_code, "No camera here", "Copy the code on the computer and paste it below.")
        }
        if (problem != null) Body(problem, goatty.dangerTone.text.c)
        SectionTitle("On the computer")
        Body("Open goatty's settings, go to Network and choose Pair a phone. Then point the camera at the code.")
        Body("goatty is at goatty.dev. On a computer without a screen, run goattyd, which comes with it. If both are in the same Tailscale network:", goatty.muted.c)
        Code("goattyd net pair --qr")
        Body("If both are in the same Wi-Fi:", goatty.muted.c)
        Code("goattyd net pair --lan --qr")
        Body("To connect over SSH:", goatty.muted.c)
        Code("goattyd ssh-code --qr")
    }
}

/** What the camera sees. [onCode] hears of a code once, until it was taken away. */
@Composable
private fun Camera(on: Boolean, onBroken: () -> Unit, onCode: (String) -> Unit) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val found by rememberUpdatedState(onCode)
    val looking by rememberUpdatedState(on)
    val view = remember { PreviewView(context).apply { implementationMode = PreviewView.ImplementationMode.COMPATIBLE } }
    AndroidView({ view }, Modifier.fillMaxSize().semantics { contentDescription = "Camera picture" })
    DisposableEffect(owner) {
        val worker = Executors.newSingleThreadExecutor()
        val main = ContextCompat.getMainExecutor(context)
        val coming = ProcessCameraProvider.getInstance(context)
        val preview = Preview.Builder().build().apply { surfaceProvider = view.surfaceProvider }
        val analysis = ImageAnalysis.Builder().setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST).build()
        var last: String? = null
        var seen = 0L
        val reader = CodeReader()
        analysis.setAnalyzer(worker) { image ->
            val text = image.use { if (looking) reader.read(it) else null }
            if (text != null) {
                val now = SystemClock.elapsedRealtime()
                // Taken away and shown again, it's meant again.
                val again = text != last || now - seen > 1_500
                last = text
                seen = now
                if (again) main.execute { if (looking) found(text) }
            }
        }
        var gone = false
        coming.addListener({
            if (gone) return@addListener
            try {
                val provider = coming.get()
                val side = listOf(CameraSelector.DEFAULT_BACK_CAMERA, CameraSelector.DEFAULT_FRONT_CAMERA).first(provider::hasCamera)
                provider.bindToLifecycle(owner, side, preview, analysis)
            } catch (e: Exception) {
                Log.w("goatty", "camera", e)
                onBroken()
            }
        }, main)
        onDispose {
            gone = true
            if (coming.isDone) runCatching { coming.get().unbind(preview, analysis) }
            worker.shutdown()
        }
    }
}

/** Finds QR codes, light ones on dark terminals too. */
class CodeReader {
    private val reader = MultiFormatReader().apply {
        setHints(mapOf(DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE), DecodeHintType.TRY_HARDER to true, DecodeHintType.ALSO_INVERTED to true))
    }

    fun read(image: ImageProxy): String? {
        // The brightness is all it takes. A row may be longer than the picture is wide.
        val plane = image.planes[0]
        val bytes = ByteArray(plane.buffer.remaining()).also(plane.buffer::get)
        return read(bytes, plane.rowStride, image.width, image.height)
    }

    fun read(bytes: ByteArray, stride: Int, width: Int, height: Int): String? = try {
        // The last row may end before its stride does.
        val whole = if (bytes.size >= stride * height) bytes else bytes.copyOf(stride * height)
        reader.decodeWithState(BinaryBitmap(HybridBinarizer(PlanarYUVLuminanceSource(whole, stride, height, 0, 0, width, height, false)))).text
    } catch (_: NotFoundException) {
        null
    } finally {
        reader.reset()
    }
}
