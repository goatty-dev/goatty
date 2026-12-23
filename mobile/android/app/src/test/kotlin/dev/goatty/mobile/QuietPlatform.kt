package dev.goatty.mobile

import dev.goatty.mobile.core.Notice
import dev.goatty.mobile.core.PaneEvent
import dev.goatty.mobile.core.Platform
import dev.goatty.mobile.core.PlatformException
import dev.goatty.mobile.core.Progress
import dev.goatty.mobile.core.TailnetWay
import dev.goatty.mobile.core.Topic

/** A phone without a keystore or a network. */
object QuietPlatform : Platform {
    override fun changed(topic: Topic) {}
    override fun paneDirty(pane: ULong) {}
    override fun paneEvent(pane: ULong, event: PaneEvent) {}
    override fun notice(notice: Notice) {}
    override fun noticeOver(key: String) {}
    override fun secretGet(name: String, interactive: Boolean): ByteArray? = null
    override fun secretPut(name: String, value: ByteArray) = throw PlatformException.Failed("no vault")
    override fun secretDelete(name: String) {}
    override fun createKey(id: String): ByteArray = throw PlatformException.Failed("no keystore")
    override fun deleteKey(id: String) {}
    override fun sign(id: String, data: ByteArray): ByteArray = throw PlatformException.Failed("no keystore")
    override fun tailnetWay(address: String): TailnetWay = TailnetWay.Off
    override fun lanWay(address: String): ULong? = null
    override fun download(url: String, path: String, progress: Progress) = throw PlatformException.Failed("no network")
}
