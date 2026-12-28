class Kestrel < Formula
  desc "Universal Rust coding agent harness with Code Mode, TUI, WASM, and Headless SDK"
  homepage "https://github.com/kunemi-group/kestrel"
  version "0.12.0"
  license "MIT"

  head do
    url "https://github.com/kunemi-group/kestrel.git", branch: "main"
    depends_on "rust" => :build
  end

  on_macos do
    on_arm do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "69a344157bfc004a5b7fe43732da6e897e5d930548e0afbee1cab055bc08c172"
    end
    on_intel do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "cecb7a1f2f1f1eef0fb5649052fc16e6666e8b20d98ec4becf4519b0ee44494f"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "51659d7d09f12e3b225e7e4a01a6c93a8c3fbf114d4a7d0d40114d89b65e257b"
    end
    on_arm do
      url "https://github.com/kunemi-group/kestrel/releases/download/v#{version}/kestrel-v#{version}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "126a3699c0e61a32d76ff324db21db0734a77ce7c945cc3076facf1cf1ac21d2"
    end
  end

  def install
    if build.head?
      system "cargo", "install", *std_cargo_args
      doc.install "README.md", "CHANGELOG.md", "kestrel.example.toml"
    else
      src_dir = Dir.glob("kestrel-v#{version}-*").find { |p| File.directory?(p) } || "."
      bin.install "#{src_dir}/kestrel"
      doc.install "#{src_dir}/README.md", "#{src_dir}/CHANGELOG.md", "#{src_dir}/kestrel.example.toml"
    end
    # Older versions cannot do this.
    if build.head? || version >= "0.10.0"
      generate_completions_from_executable(bin/"kestrel", "completions")
    end
  end

  test do
    assert_match "kestrel", shell_output("#{bin}/kestrel --version")
  end
end
