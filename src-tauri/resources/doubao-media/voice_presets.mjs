/**
 * WonderBox Atelier — 《奇盒工坊：微缩盲盒物语》官方豆包语音角色声优预设库
 *
 * 所有 speakerId 均来自火山引擎豆包语音合成 2.0 官方 `*_uranus_bigtts` 精品音色，
 * 同时兼容：
 *   1. 火山方舟 Doubao-Seed-Audio-1.5 (`speaker://<speakerId>`)
 *   2. 豆包语音合成 2.0 (`seed-tts-2.0`)
 * v3VoiceId 对应豆包语音合成 3.0 (`doubao-seed-tts-3.0`) 官方音色。
 */
export const VOICE_PRESETS = {
  atelier_host: {
    name: '工坊店主·小桃（新手引导/看板娘）',
    speakerId: 'zh_female_tianmeitaozi_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '约20岁甜美元气的潮玩盲盒小店老板娘，声音清甜温暖、带着柔和笑意，咬字清晰轻快',
    defaultEmotion: '温暖甜美、元气欢迎',
  },
  boxling_cute: {
    name: '软萌系盒灵（可颂柴犬/奶盖熊）',
    speakerId: 'zh_female_tuanzi_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '软乎乎、奶萌可爱的微型潮玩盲盒精灵，声音软糯灵动、俏皮欢快',
    defaultEmotion: '软萌开心、撒娇可爱',
  },
  boxling_playful: {
    name: '俏皮系盒灵（草莓兔/马卡龙猫）',
    speakerId: 'zh_female_sajiaoxuemei_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '活泼爱撒娇的元气少女风盒灵，语气俏皮灵动、带着一点小惊喜',
    defaultEmotion: '俏皮惊喜、轻快活泼',
  },
  boxling_cyber: {
    name: '潮酷系盒灵（霓虹赛博猫）',
    speakerId: 'zh_female_mizai_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '神秘酷飒又带点傲娇的赛博霓虹猫系潮玩精灵，声线清脆利落',
    defaultEmotion: '酷飒灵动、带点神秘傲娇',
  },
  boxling_boy: {
    name: '元气少年盒灵（探险小熊/街角少年）',
    speakerId: 'zh_male_shaonianzixin_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '阳光爽朗的少年音潮玩盒灵，语气朝气蓬勃、充满好奇心',
    defaultEmotion: '阳光元气、充满活力',
  },
  boxling_ssr: {
    name: '隐藏款 SSR 盒灵（星海圣光/大隐藏）',
    speakerId: 'zh_female_vv_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '清透空灵、自带星光梦幻感的稀有隐藏款精灵，语气温柔而充满仪式感',
    defaultEmotion: '梦幻温柔、闪耀惊喜',
  },
  customer_girl: {
    name: '橱窗女访客（心愿订单客人）',
    speakerId: 'zh_female_linjianvhai_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '来盲盒小店逛街的温柔邻家女孩，语气自然亲切、充满期待',
    defaultEmotion: '亲切期待、自然生活化',
  },
  customer_boy: {
    name: '橱窗男访客（潮玩收藏家）',
    speakerId: 'zh_male_taocheng_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '温和有礼的年轻潮玩收藏爱好者，语气轻松愉悦、真诚称赞',
    defaultEmotion: '温和轻松、惊喜赞叹',
  },
  narrator_warm: {
    name: '图鉴温情解说（微缩物语旁白）',
    speakerId: 'zh_female_xiaoxue_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '温柔治愈的绘本故事讲述者，语速舒缓柔和，像在暖灯下轻声讲微缩童话',
    defaultEmotion: '温柔治愈、舒缓讲故事',
  },
  // 《星梦拆盒间》4 位常驻核心粉丝 + 星梦主理人典藏旁白
  fan_caomei: {
    name: '草莓大福（001 元老甜系手帐粉）',
    speakerId: 'zh_female_tianmeitaozi_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '约20岁软甜温柔的治愈系少女，带着淡淡笑意、对主播无条件偏爱与赞美',
    defaultEmotion: '甜美温柔、带着笑意欢喜',
  },
  fan_lanmei: {
    name: '蓝莓冰沙（清冷芭蕾美学控）',
    speakerId: 'zh_female_xiaoxue_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '清透柔和、略带清冷文艺气息的芭蕾女生，咬字细腻舒缓、欣赏高级工艺美学',
    defaultEmotion: '清透柔和、由衷惊叹',
  },
  fan_yuanwei: {
    name: '暗夜鸢尾（深夜傲娇画师）',
    speakerId: 'zh_female_mizai_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '清脆利落、嘴硬心软微带傲娇却悄悄宠溺主播的深夜女画师',
    defaultEmotion: '傲娇轻哼、嘴硬心软',
  },
  fan_baitao: {
    name: '白桃乌龙（元气玄学气氛组）',
    speakerId: 'zh_female_sajiaoxuemei_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '活泼俏皮、元气满满的社牛少女，语速轻快有雀跃感，擅长连击热场与玄学搞笑',
    defaultEmotion: '元气雀跃、惊喜欢呼',
  },
  star_narrator: {
    name: '星梦主理人 / 典藏旁白（0.5%隐藏 & 花神加冕）',
    speakerId: 'zh_female_vv_uranus_bigtts',
    v3VoiceId: 'multi_female_tuanzi_v3_uranus_bigtts',
    persona: '空灵清透、富有法式暮光星辉仪式感的柔和女声旁白',
    defaultEmotion: '空灵梦幻、温柔庄重',
  },
}

export function resolveVoicePreset(voiceOrSpeaker = 'atelier_host') {
  const key = String(voiceOrSpeaker || 'atelier_host').trim()
  if (VOICE_PRESETS[key]) {
    return { presetId: key, ...VOICE_PRESETS[key] }
  }
  return {
    presetId: 'custom',
    name: key,
    speakerId: key.replace(/^speaker:\/\//, ''),
    v3VoiceId: key.replace(/^speaker:\/\//, ''),
    persona: '自然生动的游戏角色配音演员，吐字清晰、情感真挚',
    defaultEmotion: '自然生动',
  }
}
