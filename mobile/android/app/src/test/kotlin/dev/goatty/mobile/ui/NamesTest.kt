package dev.goatty.mobile.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class NamesTest {
    private val branch = "\uE0A0"
    private val folder = "\uF07C"
    private val linux = "\uDB80\uDF3D" // U+F033D, from the supplementary private use area

    private fun gone(vararg titles: String, cwd: String? = "/home/dev/code/api") = titles.forEach { assertNull("[$it] gave ${cleanName(it, cwd)}", cleanName(it, cwd)) }
    private fun kept(vararg titles: String, cwd: String? = "/home/dev/code/api") = titles.forEach { assertEquals(it, cleanName(it, cwd)) }

    @Test
    fun promptsAreNoNames() {
        gone("", "   ", "❯", "$", "λ", "➜ ", "~", "~/", "/", "~/code/api", "/srv/www", "~/My Projects/site", "…/web/src", "C:\\Users\\me")
        gone("dev@testhost", "dev@testhost:~", "dev@testhost: ~/code/api", "dev@testhost:~/code$", "[dev@testhost api]$", "root@10.0.0.1:/etc#")
        gone("~/code/api ❯", "❯ ~/code/api", "$folder ~/code/api $branch main", "$linux dev  $folder ~/code  $branch main ✗ ❯", "$folder api $branch main")
        gone("~/code/api on main", "~/code/api on $branch main via 🐹 v1.22", "api on $branch main [!?] took 3s", "➜  api git:(main) ✗", "web git:(main)")
        gone("╭─ ~/code/api\n╰─❯ ", "~/code/api\n❯", "✗", "$branch", "\u0007\u001b")
    }

    @Test
    fun whatRunsIsFoundInThem() {
        assertEquals("vim notes.md", cleanName("❯ vim notes.md"))
        assertEquals("make test", cleanName("~/code/api $branch main\n❯ make test"))
        assertEquals("make test", cleanName("dev@testhost:~/code$ make test"))
        assertEquals("vim notes.md", cleanName("dev@testhost: vim notes.md"))
        assertEquals("npm run dev", cleanName("$ npm run dev"))
        assertEquals("cargo build", cleanName("  $folder  cargo   build  "))
        assertEquals("lazygit", cleanName("lazygit ❯"))
        assertEquals("main.rs - nvim", cleanName("\uE7A8 main.rs - nvim"))
        assertEquals("red", cleanName("\u001b[31mred\u001b[0m"))
    }

    @Test
    fun goodTitlesStay() {
        kept("notes.md (~/docs) - VIM", "✳ Fix the login test", "htop", "zsh", "C#", "100%", "#general", "50 > 40", "\$HOME explained", "api", "api server", "api is down", "feature/login")
        kept("修正登录", "Проверка сборки", "مرحبا بالعالم", "می‌خواهم", "café naïve", "🚀 deploy", "👩‍💻", "🇩🇪 Übersetzung", "λ-calculus", "vite@5.0.1", "Is it done?", "main on fire")
    }

    @Test
    fun elseTheProgramOrTheFolder() {
        assertEquals("Fix it", nameOf("Fix it", "claude", "/srv"))
        assertEquals("zsh", nameOf("~/code/api $branch main", "zsh", "/home/dev/code/api"))
        assertEquals("zsh", nameOf("", "-zsh", null))
        assertEquals("node", nameOf("❯", "/usr/bin/node", "/srv"))
        assertEquals("api", nameOf("❯", null, "/home/dev/code/api/"))
        assertEquals("Shell", nameOf(null, null, "/"))
        assertEquals("Shell", nameOf("dev@box:~", null, null))
    }

    @Test
    fun commandsWithoutTheirPrompt() {
        assertEquals("ls -la", cleanCommand("❯ ls -la"))
        assertEquals("ls -la", cleanCommand("$folder ~/code $branch main\n❯ ls -la"))
        assertEquals("echo a > b # c", cleanCommand("echo a > b # c"))
        assertEquals("echo 50 % 3", cleanCommand("$ echo 50 % 3"))
        assertEquals("~/run.sh --all", cleanCommand("~/run.sh --all"))
        assertEquals("make", cleanCommand("dev@testhost:~/code$ make"))
        assertEquals("for x in a b; do", cleanCommand("for x in a b; do\n  echo \$x\ndone"))
        assertNull(cleanCommand("$folder api $branch main"))
        assertNull(cleanCommand("❯"))
        assertNull(cleanCommand(""))
    }

    @Test
    fun textKeepsItsLines() = assertEquals("Build failed\nsee log", cleanText("\uF00D Build failed\u0007\n\n  see   log"))

    @Test
    fun monograms() {
        assertEquals("M", monogram("Main"))
        assertEquals("WS", monogram("web shop two"))
        assertEquals("W2", monogram("work-2"))
        assertEquals("修", monogram("修正"))
        assertEquals("👩‍💻", monogram("👩‍💻 dev"))
        assertEquals("?", monogram(" - "))
        assertEquals(hueOf("abc"), hueOf("abc"))
    }
}
