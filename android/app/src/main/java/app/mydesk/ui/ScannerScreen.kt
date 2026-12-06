package app.mydesk.ui

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleOwner
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.NotFoundException
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * QR scanner: CameraX preview + ImageAnalysis decoded with ZXing core (no
 * Play Services). Calls [onResult] once with a `mydesk:` URI.
 */
@Composable
fun ScannerScreen(lifecycleOwner: LifecycleOwner, onResult: (String) -> Unit, onClose: () -> Unit) {
    val context = LocalContext.current
    var granted by remember { mutableStateOf(hasCamera(context)) }
    var hint by remember { mutableStateOf("Point the camera at the code on your PC") }
    val askCamera = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        granted = ok
    }
    LaunchedEffect(Unit) {
        if (!granted) askCamera.launch(Manifest.permission.CAMERA)
    }

    Box(Modifier.fillMaxSize().background(Color.Black)) {
        if (granted) {
            CameraPreview(lifecycleOwner, onResult = onResult, onWrongCode = { hint = "That is not a MyDesk code. Scan the code shown in MyDesk on your PC." })
            // Viewfinder: four crop marks in the accent (like the PC's QR frame).
            val accent = MyDeskTheme.tokens.accent
            Canvas(Modifier.align(Alignment.Center).size(250.dp)) {
                val l = 28.dp.toPx()
                val w = 4.dp.toPx()
                val s = size.width
                val marks = listOf(
                    Triple(Offset(0f, 0f), 1f, 1f),
                    Triple(Offset(s, 0f), -1f, 1f),
                    Triple(Offset(0f, s), 1f, -1f),
                    Triple(Offset(s, s), -1f, -1f),
                )
                for ((corner, dx, dy) in marks) {
                    drawLine(accent, corner, Offset(corner.x + dx * l, corner.y), w, StrokeCap.Round)
                    drawLine(accent, corner, Offset(corner.x, corner.y + dy * l), w, StrokeCap.Round)
                }
            }
        } else {
            Column(
                Modifier.align(Alignment.Center).padding(32.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                Text(
                    "MyDesk needs the camera to scan the pairing code on your PC. Nothing is recorded or sent anywhere.",
                    color = Color.White,
                    style = MyDeskTheme.tokens.type.body,
                    textAlign = TextAlign.Center,
                )
                MdButton("Allow camera", { askCamera.launch(Manifest.permission.CAMERA) }, height = 48.dp)
            }
        }

        Box(Modifier.fillMaxSize().safeDrawingPadding()) {
            IconButton(
                onClick = onClose,
                modifier = Modifier
                    .padding(12.dp)
                    .size(44.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(Color.Black.copy(alpha = 0.4f)),
            ) {
                Icon(MdIcons.Close, contentDescription = "Close scanner", tint = Color.White, modifier = Modifier.size(22.dp))
            }
            Text(
                hint,
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    .padding(24.dp)
                    .clip(RoundedCornerShape(14.dp))
                    .background(Color.Black.copy(alpha = 0.55f))
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                color = Color.White,
                style = MyDeskTheme.tokens.type.caption.copy(fontSize = 14.sp),
                textAlign = TextAlign.Center,
            )
        }
    }
}

private fun hasCamera(ctx: Context) =
    ContextCompat.checkSelfPermission(ctx, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED

@Composable
private fun CameraPreview(lifecycleOwner: LifecycleOwner, onResult: (String) -> Unit, onWrongCode: () -> Unit) {
    val context = LocalContext.current
    val previewView = remember { PreviewView(context).apply { scaleType = PreviewView.ScaleType.FILL_CENTER } }
    val done = remember { AtomicBoolean(false) }
    val executor = remember { Executors.newSingleThreadExecutor() }

    DisposableEffect(lifecycleOwner) {
        val main = ContextCompat.getMainExecutor(context)
        val future = ProcessCameraProvider.getInstance(context)
        var provider: ProcessCameraProvider? = null
        future.addListener({
            val p = try {
                future.get()
            } catch (e: Exception) {
                return@addListener
            }
            provider = p
            val preview = Preview.Builder().build()
            preview.setSurfaceProvider(previewView.surfaceProvider)
            val analysis = ImageAnalysis.Builder()
                .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                .build()
            analysis.setAnalyzer(executor, QrAnalyzer { text ->
                if (text.startsWith("mydesk:", ignoreCase = true)) {
                    if (done.compareAndSet(false, true)) main.execute { onResult(text) }
                } else {
                    main.execute(onWrongCode)
                }
            })
            try {
                p.unbindAll()
                p.bindToLifecycle(lifecycleOwner, CameraSelector.DEFAULT_BACK_CAMERA, preview, analysis)
            } catch (e: Exception) {
                main.execute(onWrongCode)
            }
        }, main)
        onDispose {
            provider?.unbindAll()
            executor.shutdown()
        }
    }
    AndroidView(factory = { previewView }, modifier = Modifier.fillMaxSize())
}

/** Decodes QR codes from the Y plane of YUV_420_888 frames. */
private class QrAnalyzer(private val onText: (String) -> Unit) : ImageAnalysis.Analyzer {
    private val reader = MultiFormatReader().apply {
        setHints(mapOf(DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE)))
    }
    private var buffer = ByteArray(0)

    override fun analyze(image: ImageProxy) {
        try {
            val plane = image.planes[0]
            val rowStride = plane.rowStride
            val size = rowStride * image.height
            if (buffer.size != size) buffer = ByteArray(size)
            val src = plane.buffer
            src.rewind()
            src.get(buffer, 0, minOf(src.remaining(), size))
            val source = PlanarYUVLuminanceSource(buffer, rowStride, image.height, 0, 0, image.width, image.height, false)
            val result = reader.decodeWithState(BinaryBitmap(HybridBinarizer(source)))
            onText(result.text)
        } catch (e: NotFoundException) {
            // No code in this frame.
        } catch (e: ReaderException) {
            // Damaged or partial code.
        } finally {
            reader.reset()
            image.close()
        }
    }
}
