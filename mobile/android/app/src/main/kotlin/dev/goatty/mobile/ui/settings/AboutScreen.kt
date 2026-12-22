package dev.goatty.mobile.ui.settings

import android.content.Intent
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import dev.goatty.mobile.BuildConfig
import dev.goatty.mobile.R
import dev.goatty.mobile.ui.AppState
import dev.goatty.mobile.ui.Body
import dev.goatty.mobile.ui.Group
import dev.goatty.mobile.ui.Item
import dev.goatty.mobile.ui.Leads
import dev.goatty.mobile.ui.Logo
import dev.goatty.mobile.ui.Page
import dev.goatty.mobile.ui.SectionTitle
import dev.goatty.mobile.ui.Wordmark
import dev.goatty.mobile.ui.c
import dev.goatty.mobile.ui.goatty
import dev.goatty.mobile.ui.words
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
fun AboutScreen(state: AppState) {
    val context = LocalContext.current
    var licence by remember { mutableStateOf<String?>(null) }
    val files = remember { context.assets.list("licenses").orEmpty().sorted() }
    val open = licence
    if (open != null) {
        val text by produceState<List<String>>(emptyList(), open) {
            value = withContext(Dispatchers.IO) { context.assets.open("licenses/$open").bufferedReader().use { it.readText().split("\n\n") } }
        }
        BackHandler { licence = null }
        Page(title(open), { licence = null }, scroll = false) {
            LazyColumn(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                items(text.size) { Text(text[it], style = MaterialTheme.typography.bodySmall) }
            }
        }
        return
    }
    Page("About", { state.back() }) {
        Column(Modifier.fillMaxWidth().padding(vertical = 16.dp), Arrangement.spacedBy(10.dp), Alignment.CenterHorizontally) {
            Logo(84.dp)
            Wordmark()
            Body("Version ${BuildConfig.VERSION_NAME}", goatty.muted.c)
        }
        Group {
            Item("Source code", "github.com/goatty-dev", R.drawable.ic_code, onClick = {
                runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("https://github.com/goatty-dev"))) }
                    .onFailure { state.say(it.words()) }
            })
        }
        SectionTitle("Licences")
        Group {
            for (f in files) {
                Item(title(f), null, R.drawable.ic_file_text, onClick = { licence = f }, trailing = { Leads() })
            }
        }
    }
}

private fun title(file: String) = file.substringBeforeLast('.').substringBefore("-OFL").replace('-', ' ')
