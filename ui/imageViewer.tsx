import { Image, Overlay, Text, View, effect, keymap, windowSize } from "nsh";
import { Button as ActionButton } from "nsh-longbridge";
import { actionLayout, radii } from "./design";
import { Icon, center, dark, muted, row, text, theme as t } from "./common";
import { reveal } from "./surfaces";

export type ViewerImage = { src: string; name?: string };

export function ImageViewer(p: {
  images: ViewerImage[];
  index: number;
  onChange?: (index: number) => void;
  close: () => void;
}) {
  const appear = reveal(160, 6);
  const total = () => p.images.length;
  const idx = () => Math.max(0, Math.min(p.index, Math.max(0, total() - 1)));
  const current = () => p.images[idx()];
  const step = (delta: number) => {
    if (total() <= 1 || !p.onChange) return;
    p.onChange((idx() + delta + total()) % total());
  };

  effect(() =>
    keymap.bind(
      {
        escape: p.close,
        left: () => step(-1),
        right: () => step(1),
      },
      { when: "always" }
    )
  );

  const stageW = () => Math.max(240, Math.round(windowSize().width * 0.72));
  const stageH = () => Math.max(200, Math.round(windowSize().height * 0.72));

  return (
    <Overlay
      testID="image-viewer"
      onCancel={p.close}
      style={{ position: "absolute", top: 0, bottom: 0, left: 0, right: 0 }}
    >
      <View
        testID="image-viewer-backdrop"
        accessibilityLabel="关闭图片预览"
        onPress={p.close}
        macos={{ backdrop: { material: "fullScreenUI", blending: "withinWindow" } }}
        style={{
          position: "absolute",
          top: 0,
          bottom: 0,
          left: 0,
          right: 0,
          backgroundColor: dark() ? t().paper + "c4" : t().paper + "cf",
          backdropFilter: "blur(24px)",
        }}
      />
      <View
        style={{
          position: "absolute",
          top: 0,
          bottom: 0,
          left: 0,
          right: 0,
          ...center,
          pointerEvents: "box-none",
        }}
      >
        <If when={current()}>
          {item => (
            <View
              onPress={() => {}}
              style={{
                maxWidth: stageW(),
                maxHeight: stageH(),
                borderRadius: 14,
                overflow: "hidden",
                backgroundColor: t().raised,
                borderWidth: 1,
                borderColor: t().line,
                boxShadow: t().popoverShadow,
                ...appear(),
              }}
            >
              <Image
                src={item().src}
                accessibilityLabel={item().name || "图片预览"}
                style={{ width: stageW(), height: stageH(), objectFit: "contain" }}
              />
            </View>
          )}
        </If>
      </View>
      <ActionButton
        variant="ghost"
        size="sm"
        iconOnly
        testID="image-viewer-close"
        accessibilityLabel="关闭图片预览"
        onPress={p.close}
        macos={{ backdrop: { material: "popover", blending: "withinWindow" } }}
        style={[
          actionLayout.square,
          {
            ...center,
            position: "absolute",
            top: 20,
            right: 20,
            width: 34,
            height: 34,
            borderRadius: radii.round,
            backgroundColor: dark() ? t().raised + "d8" : t().raised + "eb",
            backdropFilter: "blur(18px)",
            borderWidth: 1,
            borderColor: t().border,
            boxShadow: t().shadow,
          },
        ]}
        hoverStyle={{ backgroundColor: t().hover }}
      >
        <Icon name="x" size={16} color={t().ink} />
      </ActionButton>
      <If when={current()?.name || total() > 1}>
        <View
          style={{
            position: "absolute",
            bottom: 22,
            left: 0,
            right: 0,
            alignItems: "center",
            pointerEvents: "box-none",
          }}
        >
          <View
            macos={{ backdrop: { material: "popover", blending: "withinWindow" } }}
            style={{
              ...row,
              gap: 8,
              height: 32,
              paddingHorizontal: total() > 1 ? 6 : 12,
              borderRadius: radii.round,
              backgroundColor: dark() ? t().raised + "d8" : t().raised + "eb",
              backdropFilter: "blur(18px)",
              borderWidth: 1,
              borderColor: t().border,
              boxShadow: t().shadow,
              maxWidth: Math.max(220, Math.round(windowSize().width * 0.6)),
            }}
          >
            <If when={total() > 1}>
              <ActionButton
                variant="ghost"
                size="sm"
                iconOnly
                testID="image-viewer-prev"
                accessibilityLabel="上一张图片"
                onPress={() => step(-1)}
                style={[actionLayout.square, { ...center, width: 24, height: 24, borderRadius: radii.round }]}
                hoverStyle={{ backgroundColor: t().hover }}
              >
                <Icon name="chevron_left" size={13} color={t().ink} />
              </ActionButton>
            </If>
            <If when={current()?.name}>
              <Text style={{ ...text(12, 480, t().ink), numberOfLines: 1, flexShrink: 1 }}>
                {current()!.name}
              </Text>
            </If>
            <If when={total() > 1}>
              <Text style={muted(11.5, 500)}>
                {idx() + 1} / {total()}
              </Text>
              <ActionButton
                variant="ghost"
                size="sm"
                iconOnly
                testID="image-viewer-next"
                accessibilityLabel="下一张图片"
                onPress={() => step(1)}
                style={[actionLayout.square, { ...center, width: 24, height: 24, borderRadius: radii.round }]}
                hoverStyle={{ backgroundColor: t().hover }}
              >
                <Icon name="chevron_right" size={13} color={t().ink} />
              </ActionButton>
            </If>
          </View>
        </View>
      </If>
    </Overlay>
  );
}
