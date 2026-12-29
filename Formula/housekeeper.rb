class Housekeeper < Formula
  # 저장소 설명 및 홈페이지
  desc "Ultra-fast macOS leaf directory disk scanner, TUI cleaner, and MCP server"
  homepage "https://github.com/kklyoon/housekeeper"
  version "0.1.3"
  license "MIT"

  # Apple Silicon(arm64) macOS 릴리즈 바이너리 전용 설정
  on_macos do
    on_arm do
      url "https://github.com/kklyoon/housekeeper/releases/download/v#{version}/housekeeper-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "208a314d0de5e77564cd784b6191a8a22fbc0e9c73fa35a041530740f28cd472"
    end
  end

  def install
    # 압축 해제된 디렉토리 내 실행 바이너리를 Homebrew bin 경로에 설치
    bin.install "housekeeper"
  end

  test do
    # 설치 후 버전 출력 정상 여부 검증
    assert_match version.to_s, shell_output("#{bin}/housekeeper --version")
  end
end
