/**
 * Card.tsx - One playing card: face, back or empty slot, with selection and layout animation.
 *
 * Changes:
 * - 2026-09-09: Created.
 * - 2026-12-08: Header added.
 */
import React from 'react';
import type { Card as CardType } from './types';
import { motion } from 'framer-motion';

interface CardProps {
    card?: CardType;
    isBack?: boolean;
    isEmpty?: boolean;
    onClick?: () => void;
    selected?: boolean;
    className?: string;
    layoutId?: string;
}

// Module-private: exporting a non-component from a component file breaks Fast
// Refresh, and nothing outside this file uses it.
const getCardFileName = (card: CardType): string => {
    if (card.rank === 'Joker') {
        return 'Joker.svg'; 
    }

    let rankStr = '';
    if (typeof card.rank === 'object') {
        rankStr = card.rank.Number.toString();
    } else {
        switch (card.rank) {
            case 'Ace': rankStr = 'A'; break;
            case 'Jack': rankStr = 'J'; break;
            case 'Queen': rankStr = 'Q'; break;
            case 'King': rankStr = 'K'; break;
        }
    }

    const suitStr = card.suit ? card.suit[0] : ''; // H, D, C, S
    
    return `${rankStr}${suitStr}.svg`;
};

const Card: React.FC<CardProps> = ({ card, isBack, isEmpty, onClick, selected, className, layoutId }) => {
    if (isEmpty) {
        // An open hand slot. It used to be a 30%-opacity slate-800 border on
        // a near-black board, which all but vanished; a dashed, lighter
        // outline with a faint fill reads as "a card goes here" without
        // being mistaken for a card.
        return (
            <div
                data-testid="empty-slot"
                className={`aspect-[5/7] border-2 border-dashed border-slate-500/60 bg-slate-700/20 flex-shrink-0 ${className ?? ''}`}
            />
        );
    }

    const fileName = isBack ? 'RED_BACK.svg' : (card ? getCardFileName(card) : 'RED_BACK.svg');
    const src = `/cards/${fileName}?v=2`;

    return (
        <motion.div 
            layoutId={layoutId}
            onClick={onClick}
            // Lift is a share of the card's own height rather than a fixed 24px,
            // so selection reads the same on a 60px phone card and a 120px
            // desktop one instead of nearly clearing the small card. The hand
            // leaves room for it above the row (.hand-status in index.css) -
            // change the two together.
            animate={{ 
                y: selected ? '-16%' : 0,
                scale: 1,
                opacity: 1
            }}
            whileHover={onClick && !selected ? { y: '-6%' } : {}}
            whileTap={onClick ? { scale: 0.95 } : {}}
            // Selection should be instant, no "normal delay" getting there
            transition={selected ? { duration: 0 } : { type: 'spring', stiffness: 300, damping: 20 }}
            className={`transition-shadow aspect-[5/7] flex-shrink-0
                ${selected ? 'ring-4 ring-blue-500 shadow-[0_40px_60px_-10px_rgba(59,130,246,0.5)] z-50' : 'shadow-md'} 
                ${onClick ? 'cursor-pointer' : ''}
                ${className ?? ''}`}
        >
            <img 
                src={src} 
                alt={isBack ? 'Card Back' : fileName} 
                className="w-full h-full object-contain"
                draggable={false}
            />
        </motion.div>
    );
};

export default Card;
