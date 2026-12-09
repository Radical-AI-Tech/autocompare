cask "autocompare" do
  version "1.1.1"
  sha256 :no_check

  url "https://github.com/Radical-AI-Tech/autocompare/releases/download/v#{version}/AutoCompare-#{version}-macos-universal.dmg"
  name "AutoCompare"
  desc "Side-by-side text, folder, archive, table, hex, 3-way merge, and media comparison"
  homepage "https://github.com/Radical-AI-Tech/autocompare"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on macos: ">= :ventura"

  app "AutoCompare.app"
  binary "#{appdir}/AutoCompare.app/Contents/MacOS/autocompare-desktop", target: "autocompare-desktop"

  zap trash: [
    "~/Library/Application Support/autocompare",
    "~/Library/Application Support/com.autocompare.desktop",
    "~/Library/Caches/com.autocompare.desktop",
    "~/Library/Preferences/com.autocompare.desktop.plist",
    "~/Library/Saved Application State/com.autocompare.desktop.savedState",
  ]
end
