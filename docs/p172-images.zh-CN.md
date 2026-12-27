# P17.2 分块边缘、透明度、分辨率组与多层裁剪

Linux x86-64 上，用 libheif 1.23.7 的实验构建和 Rust 的实验构建读取同一文件，**44/44** 份的平面字节相同。Rust 默认构建另读 **40/40** 份。其余 4 份需要实验接口查询分辨率组。写入存在一个可复现差异，原版写出的 4 份带透明度输入的 `tili` 文件都丢失 Alpha。Rust 写出的 8 份透明 `tili` 均保留 Alpha，原版也能读。

[逐文件记录](p17/images.csv) 中 `input` 和 `stored` 分开记录输入及写入后的透明度。`same` 表示对同一文件读回的尺寸、图像标记和可见平面字节一致。测试用程序生成 8 位 YCbCr 4:2:0 和可选的 8 位 Alpha，按行比较 Y、Cb、Cr 和 Alpha，跳过内存行尾的填充字节。

| 类型 | Rust 写 | 原版写 | 核验内容 |
| --- | ---: | ---: | --- |
| 普通 Grid | 12 | 6 | 完整画布及逐块 Alpha |
| 实验 `tili` | 12 | 6 | 随机取块、复读、独立透明蒙版和预乘标记 |
| `pymd` | 2 | 2 | 每份 2 组、每组 3 层的 ID、倍率、行列数和全部图像 |
| 多层派生图 | 4 | 0 | 两种裁剪原点、两次重复引用、6 处 `clap` 和旋转镜像后的 148×144 主图 |

范围均含 HEVC 和 AV1。另复跑 [P16.2 的 39 份分层样本](p16/layers.csv)，输出 CSV 逐字节一致。两轮样本分别计数。

## 尾块与透明图块

`heif_context_add_image_tile` 的 AV1、HEVC 路径允许按完整尺寸提交图块，右侧和底部也可只提交精确可见的部分。代码按各平面的采样间距独立重复末列和末行，保留调用者原始图像，临时平面计入上下文资源预算。实验 `tili` 以创建时给定的图块尺寸为准。普通 Grid 由首次提交确定标准尺寸。若首块为尾块且自身不足以覆盖画布，仅在可唯一反推标准尺寸时接受。直接批量编码的 `heif_context_encode_grid` 仍要求等尺寸输入。

- 对 65×65 和 123×119 两种画布，按右下、左上、左下、右上的次序提交 2×2 块。右下角的可见面积分别为 1×1 和 59×55。错误尺寸及缺失 Alpha 的中间提交应失败，随后用正确图块重试。
- 独立对照由 C++ 客户端自行复制边缘至 64×64 后编码。24/24 份 Rust 自动补边文件与各自的对照文件逐字节相同。12 份普通 Grid 在默认和实验构建中写入的文件也相同。原版写入测试仅用客户端补边的 123×119 画布。
- 普通 Grid 的预乘引用位于各颜色图块，画布句柄的预乘标志在两端均为假。实验 `tili` 用两个独立的单项分块分别承载颜色与单色 Alpha，以 `auxl` 和可选的 `prem` 关联。按块号 3、0、1、2、3 读回整块，比较包含补边区域的全部像素。
- Rust 的 `mux_tiled_with_alpha` 接收已编码的等尺寸块及蒙版。两个目录须有相同的编码格式、画布、分块和方向。通过 `ImageIndex::alpha_image_id` 取蒙版 ID，`tiled_item` 按存储坐标取码流，`TiledLayout::visible_tile_size` 给出该块有效区域。未扩展到异构、多维分块或整张 `tili` 的解码。

## 分组与裁剪

`ImageCollection::write_pyramids` 一次写入多个互不重叠的分辨率组。单元测试覆盖选层、重复 ID 和空组拒绝。C++ 客户端交错写入两组 64、128、256 边长的独立图，以乱序 ID 建组，两个读取端分别枚举并解码六层。未验证一个组内混用独立图和 Grid。

[派生图生成器](../crates/heif-core/examples/p172_images.rs) 复用现有封装接口。从 96×96 编码图开始，依次经过 `iden → grid → iden → grid → iden → iden`，每一级单独裁剪，两个 Grid 各重复使用同一子图。最内层裁剪起点取 (2, 4) 和 (3, 1)，检查各层显示尺寸，两个 C++ 读取端对照最终平面。此项只验证 Rust 写出的文件。

## 复现

预先准备启用了实验接口的 libheif 1.23.7 安装目录，设为 `EXPERIMENTAL`。确保编解码依赖能由 pkg-config 和动态链接器找到。使用 [C++ 客户端](../benchmarks/c-api/p172_images.cc) 的同一个实验可执行文件切换动态库，默认接口另编译去掉实验调用的版本。对照程序检查加载路径与导出符号。实测 Rust 默认构建导出 466 个 `heif_*` 符号，实验构建导出 470 个。

```sh
cargo test --locked -p heif-core --test pair layers
cargo build --locked -p heif-core --example p172_images
out="${CARGO_TARGET_DIR:-target}/debug"
mkdir -p target/p172/stable target/p172/experimental
cargo build --locked -p heif-capi
cp "$out/libheif.so" target/p172/stable/libheif.so.1
cargo build --locked -p heif-capi --features experimental-images
cp "$out/libheif.so" target/p172/experimental/libheif.so.1
python3 -B benchmarks/c-api/p172_images.py --prefix "$EXPERIMENTAL" \
  --rust target/p172/experimental/libheif.so.1 \
  --stable target/p172/stable/libheif.so.1 \
  --derived "$out/examples/p172_images" --output target/p172/images.csv
```
