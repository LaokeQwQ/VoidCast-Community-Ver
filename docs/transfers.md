# 团队素材 · Signed media

## 从 0.3.0 升级

0.3.1 使用 **ML-DSA-65** 校验 v2 素材清单。从本机导入的文件、工程和插件不需要转换。

- **操作员**：演出前向素材发行方领取新版 `transfer.pub` 和配套的 `.voidasset.json`。保留旧版本的安装包和公钥备份，退出软件，换好新公钥再打开。按 **F8** 选择新清单。缓存内容一致时，软件会核对大小和 SHA-256，更新凭据，不会重新下载。旧凭据不能用于局域网分享。
- **发行方**：在新的受限目录生成独立密钥。用确认过来源的原始媒体和下载地址重新签发清单，分发前先离线核验。旧密钥和清单不能靠改名、改版本号或添加前缀升级。分发目录中只放公钥和清单，私钥留在签发机。
- **混用版本**：演出机应先在编排模式核对常用素材，再统一切换。新旧版本各用各的公钥和清单。不要在演出中替换程序、密钥或缓存。

## 在发行方电脑上签发

签名工具只在发行方电脑上运行。使用 Go 1.26.2 或更新版本，从仓库根目录编译。示例用仓库里的图片；请替换为你确认过的媒体文件及其实际 HTTPS 下载地址。先在本机准备仅发行人员能访问的新目录。

```powershell
go build -mod=readonly -o ./voidcast-sign.exe ./cmd/voidcast-sign
$keys = Join-Path $HOME 'VoidCast-Publisher-v2'
New-Item -ItemType Directory -Path $keys -ErrorAction Stop | Out-Null
./voidcast-sign.exe keygen --private "$keys/publisher.key" --public "$keys/transfer.pub"
./voidcast-sign.exe sign --private "$keys/publisher.key" --file ./assets/samples/stage_monolith_still.png --url https://media.example.org/stage.png --out "$keys/stage.voidasset.json"
./voidcast-sign.exe verify --public "$keys/transfer.pub" --manifest "$keys/stage.voidasset.json" --file ./assets/samples/stage_monolith_still.png
```

`keygen` 只在初始化或轮换时使用。工具不会覆盖密钥或清单。`verify` 只在本机核对签名、长度和 SHA-256。请勿修改清单里的字段顺序、JSON 转义或网址，也不要将长期凭据写进网址。

将 `transfer.pub` 通过可信渠道放到演出机的 Studio 设置目录，也可将 `VOIDCAST_ASSET_PUBLIC_KEY` 设为这个公钥的绝对路径。私钥 `publisher.key` 不要复制到演出机或仓库。局域网互传默认关闭，节点间使用明文 HTTP，只在可信私网启用。签名校验不提供内容保密。

## Upgrading from 0.3.0

The 0.3.1 client accepts ML-DSA-65 v2 manifests. For shared media, obtain a fresh `transfer.pub` and matching manifests from the publisher. Keep the old files separately until the show machines have been checked. Exit Studio, install the public key in the settings directory and restart. Select a new manifest in **F8** before the show. Matching cached bytes are reused after verification. Old receipts cannot authorize LAN sharing. Local projects and imports need no changes.

Publishers: create a new pair once, sign verified original files and check the public key, manifest and local file with `voidcast-sign verify` as above. Keep the seed private. Never re-label a legacy key or embed long-lived credentials in the URL. Distribute the public key over a trusted channel. LAN sharing is off by default and uses plain HTTP on your trusted subnet.
