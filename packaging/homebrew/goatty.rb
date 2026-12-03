# The Homebrew cask for goatty.app. release.yml fills in the version and the
# checksum of the release's universal .zip (scripts/homebrew-cask.sh) and
# pushes it to the tap goatty-dev/homebrew-tap (docs/releasing.md):
#   brew install --cask goatty-dev/tap/goatty
cask "goatty" do
  version "0.0.0"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"

  url "https://github.com/goatty-dev/goatty/releases/download/v#{version}/goatty-#{version}-universal-macos.zip"
  name "goatty"
  desc "GPU-rendered terminal with a managed zsh and a GUI for every setting"
  homepage "https://github.com/goatty-dev/goatty"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on macos: ">= :big_sur"

  app "goatty.app"
  binary "#{appdir}/goatty.app/Contents/MacOS/goatty"
  binary "#{appdir}/goatty.app/Contents/MacOS/goattyd"
end
